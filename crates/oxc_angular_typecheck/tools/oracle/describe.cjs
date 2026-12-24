/**
 * The JSON form of what ngtsc's type checking gets and returns. A field that is null, false or
 * empty is left out when the golden file is written.
 */
const { ts } = require('../../../oxc_angular_tcb/tools/oracle/upstream.cjs')

/** `[start, end]` of a node without the space before it. */
const nodeSpan = (node) => [node.getStart(), node.getEnd()]

/** The value of an enum option as it is written in a tsconfig. */
const ENUMS = {
  target: ts.ScriptTarget,
  module: ts.ModuleKind,
  moduleResolution: ts.ModuleResolutionKind,
}

/** Compiler options as a tsconfig has them. */
function compilerOptions(options) {
  const result = {}
  for (const [key, value] of Object.entries(options)) {
    if (value === undefined || typeof value === 'function') continue
    result[key] = key in ENUMS ? ENUMS[key][value] : value
  }
  if (options.lib !== undefined) {
    // The names of files. Some specs have names of a tsconfig, for which there is no file.
    result.lib = options.lib.flatMap((file) => /^lib\.(.+)\.d\.ts$/.exec(file)?.[1] ?? [])
    if (result.lib.length === 0) {
      delete result.lib
      result.noLib = true
    }
  }
  return result
}

class Describer {
  /** @param {(file: string) => string} relative makes a path independent of this machine */
  constructor(relative = (file) => file) {
    this.relative = relative
  }

  diagnostic(diagnostic) {
    const { file, start, length, code, category, messageText, relatedInformation } = diagnostic
    return {
      code: code < 0 ? `NG${ts.formatDiagnostic(diagnostic, HOST).match(/TS-99(\d+)/)[1]}` : code,
      category: ts.DiagnosticCategory[category],
      file: file && this.relative(file.fileName),
      span: file && start !== undefined ? [start, length] : null,
      message: this.relativeText(ts.flattenDiagnosticMessageText(messageText, '\n')),
      related: relatedInformation?.map((related) => this.diagnostic(related)),
    }
  }

  /** A message, which can have a file name anywhere. */
  relativeText(text) {
    return this.root === undefined ? text : text.replaceAll(`${this.root}/`, '')
  }

  /** `SourceMapping`. */
  mapping(mapping) {
    if (mapping.type === 'direct') return { type: 'direct' }
    return {
      type: mapping.type,
      node: nodeSpan(mapping.node),
      // The text of an inline template is the text of the source file, of an external one the file.
      template: mapping.template,
      url: mapping.type === 'external' ? this.relative(mapping.templateUrl) : null,
    }
  }
}

const HOST = {
  getCurrentDirectory: () => '/',
  getCanonicalFileName: (file) => file,
  getNewLine: () => '\n',
}

module.exports = { compilerOptions, Describer, nodeSpan }
