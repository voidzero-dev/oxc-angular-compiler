import { existsSync, readFileSync } from 'node:fs'
import { dirname, isAbsolute, join } from 'node:path'

import type { ErrorPayload, Rolldown } from 'vite'

interface Diagnostic {
  message: string
  helpMessage?: string | null
  codeframe?: string | null
  code?: { scope?: string | null; name?: string | null } | null
}

/**
 * The text to report for a compiler diagnostic, with Angular's code for it as the Angular CLI
 * prints it (`NG1010: …`). Rollup shows only this string, so the help text is appended to it: for
 * a template parse error that is where the error is (`file:line:column`).
 */
export function describeDiagnostic(diagnostic: Diagnostic): string {
  const code = diagnostic.code?.name
  const message = code?.startsWith('NG') ? `${code}: ${diagnostic.message}` : diagnostic.message
  return diagnostic.helpMessage ? `${message}\n${diagnostic.helpMessage}` : message
}

/** One error, with where it is if that is known. */
export interface ReportedError {
  message: string
  /** `line` starts at 1 and `column` at 0, like Rollup's. */
  loc?: { file: string; line: number; column: number }
  /** Whether the message shows the code at `loc` already (Sass). */
  framed?: boolean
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
 * every error: the messages joined, at the location of the first that has one. Vite's dev server
 * adds the code at that location.
 *
 * A build gives the `module` that is compiled. Rolldown takes every error for one in that file, so
 * only a location there can be the error's. The code of the errors, which Rolldown does not add
 * itself, names the other files.
 */
export function combineErrors(
  errors: ReportedError[],
  module?: string,
): Rolldown.RollupError | undefined {
  if (errors.length === 0) return undefined
  const message = errors.map((error) => error.message).join('\n\n')
  const loc = errors.find((error) => error.loc)?.loc
  if (!loc) return { message }
  if (module === undefined) return { message, id: loc.file, loc }
  const frames = errors.flatMap((error) => {
    const frame = error.framed ? undefined : codeFrame(error.loc)
    if (frame === undefined) return []
    const { file, line, column } = error.loc!
    const position = `:${line}:${column + 1}`
    const isNamed = file === module || error.message.endsWith(position)
    return isNamed && errors.length === 1 ? frame : `${file}${position}\n${frame}`
  })
  return {
    message,
    ...(loc.file === module && { id: module, loc }),
    ...(frames.length > 0 && { frame: frames.join('\n\n') }),
  }
}

/**
 * What a hook warns with for a diagnostic of the compiled file `id`. A build gives the `module`, and
 * prints the message of a warning only, so that starts with where it is, like an error's does.
 */
export function reportedWarning(
  diagnostic: Diagnostic,
  id: string,
  module?: string,
): Rolldown.RollupError {
  const warning = reportedDiagnostic(diagnostic, id)
  const log = combineErrors([warning], module)!
  const { loc } = warning
  if (module === undefined || !loc) return log
  const position = `:${loc.line}:${loc.column + 1}`
  if (warning.message.endsWith(position)) return log
  return { ...log, message: `${loc.file}${position}\n${log.message}` }
}

/** `errors` as what shows them in the error overlay of a page that is open. */
export function overlayError(errors: ReportedError[], plugin: string): ErrorPayload {
  const { message, id, loc } = combineErrors(errors)!
  const frame = errors.find((error) => error.loc)?.framed ? undefined : codeFrame(loc)
  return { type: 'error', err: { message, stack: '', id, loc, frame, plugin } }
}

/**
 * The lines around `loc`, in the format Vite's code frames have. `text` is what the file is
 * compiled as, if that is another text.
 */
export function codeFrame(loc: Rolldown.RollupError['loc'], text?: string): string | undefined {
  if (!loc?.file) return undefined
  let lines: string[]
  try {
    lines = (text ?? readFileSync(loc.file, 'utf-8')).split(/\r?\n/)
  } catch {
    return undefined
  }
  if (loc.line > lines.length) return undefined
  const first = Math.max(loc.line - 3, 0)
  const shown = lines.slice(first, loc.line + 2)
  const width = Math.max(3, String(first + shown.length).length + 1)
  // Of a very long line (minified code), the part around the error.
  const start = loc.column > 120 ? loc.column - 60 : 0
  const cut = (line: string, from: number) =>
    `${from > 0 ? '…' : ''}${line.slice(from, from + 120)}${line.length > from + 120 ? '…' : ''}`
  return shown
    .flatMap((line, index) => {
      const number = first + index + 1
      const text = `${String(number).padEnd(width)}|  ${cut(line, number === loc.line ? start : 0)}`
      if (number !== loc.line) return text
      const marker = ' '.repeat(loc.column - start + (start > 0 ? 1 : 0))
      return [text, `${' '.repeat(width)}|  ${marker}^`]
    })
    .join('\n')
}
