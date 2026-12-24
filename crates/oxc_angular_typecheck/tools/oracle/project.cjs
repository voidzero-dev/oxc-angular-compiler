/** Records a project on the disk, as one case without the texts of its files. */
const fs = require('node:fs')
const path = require('node:path')

const { writeCases } = require('./golden.cjs')

/**
 * Compiles a project as `ngc --noEmit` does. The file has what `ngc` reports, and also what each of
 * its stages finds, since `ngc` stops at the first stage with an error.
 */
function recordProject(recorder, tsconfig, { out, lenient, copy, stable }) {
  tsconfig = path.resolve(tsconfig)
  const root = path.dirname(tsconfig)
  recorder.describer.root = root
  recorder.describer.relative = (file) =>
    file.startsWith(`${root}/`) ? path.relative(root, file) : file
  recorder.start(path.basename(root))
  recorder.disk = () => ({})

  const ng = recorder.load('compiler-cli/index.ts')
  const compile = recorder.load('compiler-cli/src/perform_compile.ts')
  const { InliningMode } = recorder.load('compiler-cli/src/ngtsc/program_driver/index.ts')
  const { options, rootNames, errors } = ng.readConfiguration(tsconfig, {
    noEmit: true,
    ...(stable && { stableTypeOrdering: true }),
  })
  if (errors.length > 0) throw new Error(compile.formatDiagnostics(errors))
  const host = ng.createCompilerHost({ options })
  host.writeFile = () => {
    throw new Error('Nothing is written')
  }
  if (lenient) {
    host.resourceNameToFileName = (url, from) => path.resolve(path.dirname(from), url)
    host.readResource = (file) => (/\.s?css$/.test(file) ? '' : fs.readFileSync(file, 'utf8'))
  }

  const { program, diagnostics } = compile.performCompilation({
    rootNames,
    options,
    host,
    gatherDiagnostics: (program) => {
      if (copy) program.compiler.programDriver.inliningMode = InliningMode.CopySourceToTcb
      // Checks everything, also if a later stage would not run.
      program.getNgSemanticDiagnostics()
      return compile.defaultGatherDiagnostics(program)
    },
  })
  if (program === undefined) throw new Error(diagnostics.map((d) => d.messageText).join('\n'))
  const stages = {
    options: [...program.getTsOptionDiagnostics(), ...program.getNgOptionDiagnostics()],
    syntactic: program.getTsSyntacticDiagnostics(),
    semantic: program.getTsSemanticDiagnostics(),
    angular: program.getNgSemanticDiagnostics(),
  }
  const [record] = recorder.cases
  record.copies = copy
  record.stages = Object.fromEntries(
    Object.entries(stages).map(([stage, found]) => [
      stage,
      found.map((diagnostic) => recorder.describer.diagnostic(diagnostic)),
    ]),
  )
  const relative = ([name, text]) => [recorder.describer.relative(name), text]
  record.shims = record.shims.map(relative)
  for (const [stage, found] of Object.entries(record.stages))
    console.log(`${stage}: ${found.length}`)
  writeCases(path.resolve(out), { source: [path.basename(root)] }, recorder.cases, new Map())
}

module.exports = { recordProject }
