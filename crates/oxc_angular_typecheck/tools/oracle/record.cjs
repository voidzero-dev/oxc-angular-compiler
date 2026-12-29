/**
 * Records what ngtsc's template type checker gets and returns, while a spec or a compilation runs.
 *
 * A recording is a list of cases. Each is a program with the check files that ngtsc made for it
 * and with everything it reported. The format is that of `../../tests/support/golden.rs`.
 */
const { Recorder } = require('../../../oxc_angular_tcb/tools/oracle/record.cjs')
const { ts } = require('../../../oxc_angular_tcb/tools/oracle/upstream.cjs')
const { compilerOptions, Describer, nodeSpan } = require('./describe.cjs')

const TYPECHECK = 'compiler-cli/src/ngtsc/typecheck'
const PLACEHOLDER = /^export const (MODULE|USED_FOR_NG_TYPE_CHECKING) = true;$/

class CaseRecorder {
  constructor(cache) {
    this.recorder = new Recorder(cache)
    this.load = (file) => this.recorder.load(file)
    this.describer = new Describer()
    this.cases = []
    /** The checkers of the running spec that `setup` made, with their options. */
    this.checkers = []
    /** The error that ended the generation of the check files of the last compilation. */
    this.fatal = null
    /** Whether a whole compilation runs, which is recorded as one case. */
    this.compiling = false
    this.hook()
  }

  hook() {
    const recorder = this
    const checker = this.load(`${TYPECHECK}/src/checker.ts`)
    const { ensureAllShimsForAllFiles } = checker.TemplateTypeCheckerImpl.prototype
    checker.TemplateTypeCheckerImpl.prototype.ensureAllShimsForAllFiles = function (...args) {
      recorder.sawChecker(this)
      try {
        return ensureAllShimsForAllFiles.apply(this, args)
      } catch (error) {
        recorder.fatal = error
        throw error
      }
    }
    const { ensureAllShimsForOneFile } = checker.TemplateTypeCheckerImpl.prototype
    checker.TemplateTypeCheckerImpl.prototype.ensureAllShimsForOneFile = function (...args) {
      recorder.sawChecker(this)
      return ensureAllShimsForOneFile.apply(this, args)
    }
    const { ensureShimForComponent } = checker.TemplateTypeCheckerImpl.prototype
    checker.TemplateTypeCheckerImpl.prototype.ensureShimForComponent = function (...args) {
      recorder.sawChecker(this)
      return ensureShimForComponent.apply(this, args)
    }

    const extended = this.load(`${TYPECHECK}/extended/src/extended_template_checker.ts`)
    this.Extended = extended.ExtendedTemplateCheckerImpl
    extended.ExtendedTemplateCheckerImpl = class extends this.Extended {
      constructor(typeChecker, checker, factories, options) {
        super(typeChecker, checker, factories, options)
        recorder.sawExtended(typeChecker, factories, options)
      }
    }

    const compile = this.load('compiler-cli/src/perform_compile.ts')
    const { performCompilation } = compile
    this.unhooked = { performCompilation }
    compile.performCompilation = (args) => {
      this.compiling = true
      this.fatal = null
      try {
        const result = performCompilation(args)
        this.compilation(result, args)
        return result
      } finally {
        this.compiling = false
      }
    }
    this.formatDiagnostics = compile.formatDiagnostics
    this.exitCodeFromResult = compile.exitCodeFromResult

    this.files = this.load('compiler-cli/src/ngtsc/file_system/index.ts')
    this.factories = this.load(`${TYPECHECK}/extended/index.ts`).ALL_DIAGNOSTIC_FACTORIES
    this.Semantics = this.load(
      `${TYPECHECK}/template_semantics/src/template_semantics_checker.ts`,
    ).TemplateSemanticsCheckerImpl
    this.Validator = this.load('compiler-cli/src/ngtsc/validation/index.ts').SourceFileValidator
  }

  sawChecker(checker) {
    if (!this.compiling && !this.checkers.some((seen) => seen.checker === checker)) {
      this.checkers.push({ checker, extended: [] })
    }
  }

  sawExtended(checker, factories, options) {
    if (this.compiling || factories.length === 0) return
    this.sawChecker(checker)
    this.checkers.find((seen) => seen.checker === checker).extended.push({ factories, options })
  }

  // ----------------------------------------------------------------- the program

  /**
   * The check files, and the sources with inline code. ngtsc's program has a placeholder for each
   * source file without a check file.
   */
  shims(checker) {
    const texts = (program) =>
      new Map(program.getSourceFiles().map((file) => [file.fileName, file.text]))
    const before = texts(checker.originalProgram)
    return [...texts(checker.programDriver.getProgram())].filter(
      ([name, text]) => before.get(name) !== text && !PLACEHOLDER.test(text.trim()),
    )
  }

  /** `FileTypeCheckingData` of each source file with a check file. */
  sources(checker) {
    const result = []
    for (const sf of checker.originalProgram.getSourceFiles()) {
      const file = checker.state.get(sf.fileName)
      if (file === undefined || file.shimData.size === 0) continue
      const [[shim, data]] = file.shimData
      result.push({
        file: this.describer.relative(sf.fileName),
        shim: this.describer.relative(shim),
        hasInlines: file.hasInlines,
        genesis: data.genesisDiagnostics.map((d) => this.templateDiagnostic(d)),
        classes: [...data.data].map(([id, block]) => this.class(checker, sf, file, id, block)),
      })
    }
    return result
  }

  /** A diagnostic that is not translated from the check file. One without an id has no template. */
  templateDiagnostic(diagnostic) {
    return { id: diagnostic.typeCheckId, ...this.describer.diagnostic(diagnostic) }
  }

  class(checker, sf, file, id, block) {
    const { templateSources, hostBindingSources } = file.sourceManager
    let node
    const visit = (child) => {
      if (ts.isClassDeclaration(child) && file.sourceManager.getTypeCheckId(child) === id) {
        node = child
      } else if (node === undefined) ts.forEachChild(child, visit)
    }
    visit(sf)
    const mapping = templateSources.get(id)?.mapping
    const meta = checker.getDirectiveMetadata(node)
    return {
      id,
      name: node.name.text,
      nameSpan: nodeSpan(node.name),
      isComponent: meta?.isComponent ?? false,
      isStandalone: meta?.isStandalone ?? false,
      template: mapping && this.describer.mapping(mapping),
      host: hostBindingSources.has(id),
      parse: block.templateParsingDiagnostics.map((d) => this.templateDiagnostic(d)),
      hasTemplate: block.template !== null,
      binding: this.recorder.boundTargets.get(block.boundTarget),
      node,
    }
  }

  /** `getDiagnosticsForFile` of each file that has any. */
  templateDiagnostics(checker) {
    const result = []
    for (const { fileName } of checker.originalProgram.getSourceFiles()) {
      if (!checker.state.get(fileName)?.shimData.size) continue
      const sf = checker.originalProgram.getSourceFile(fileName)
      result.push(...checker.getDiagnosticsForFile(sf, /* WholeProgram */ 1))
    }
    return result.map((diagnostic) => this.describer.diagnostic(diagnostic))
  }

  /** What a run of checks reports for each class. */
  classDiagnostics(sources, run) {
    return sources.flatMap(({ classes }) =>
      classes.flatMap(({ node }) => run(node).map((d) => this.describer.diagnostic(d))),
    )
  }

  // -------------------------------------------------------------------- the cases

  /** Call it before a spec, whose name `title` is. */
  start(title) {
    this.title = title
    this.recorder.context = title
    this.recorder.bindings = []
    this.recorder.blocks = []
    this.checkers = []
  }

  /** Call it after a spec: records the checkers that `setup` made. */
  finish() {
    // Two specs have a parser that fails for the files of templates. Nothing parses them here.
    if (this.title.includes('template parse failures')) this.checkers = []
    for (const { checker, extended } of this.checkers) {
      let shims
      try {
        checker.generateAllTypeCheckBlocks()
        shims = this.shims(checker)
      } catch (error) {
        console.log(`not recorded: ${this.title}: ${error.message.split('\n')[0]}`)
        continue
      }
      const { originalProgram: program, programDriver } = checker
      const options = { ...program.getCompilerOptions() }
      const sources = this.sources(checker)
      const typeChecker = program.getTypeChecker()
      const run = (factories, options) => {
        const extended = new this.Extended(checker, typeChecker, factories, options)
        return this.classDiagnostics(sources, (node) => extended.getDiagnosticsForComponent(node))
      }
      this.cases.push({
        name: this.title,
        options: { compilerOptions: compilerOptions(options) },
        // The typings are read when a file imports them.
        roots: program
          .getRootFileNames()
          .filter((name) => !this.isShim(name) && !name.startsWith('/node_modules/')),
        files: this.programFiles(program),
        copies: programDriver.inliningMode === 2,
        shims,
        sources,
        template: this.templateDiagnostics(checker),
        semantics: this.classDiagnostics(sources, (node) =>
          new this.Semantics(checker).getDiagnosticsForComponent(node),
        ),
        // All checks with the options of the program, and those that the spec has run.
        extended: run(this.factories, options),
        runs: extended.map(({ factories, options }) => ({
          checks: factories.map(({ name }) => name),
          options,
          diagnostics: run(factories, options),
        })),
      })
    }
    this.checkers = []
  }

  isShim(name) {
    return name.endsWith('.ngtypecheck.ts')
  }

  programFiles(program) {
    return program
      .getSourceFiles()
      .filter(({ fileName }) => !this.isShim(fileName))
      .map(({ fileName, text }) => [fileName, text])
  }

  /** Records a whole compilation: the files on the disk, and all that `ngc` reports. */
  compilation({ diagnostics, program }, { options }) {
    // The specs that expect a failure to start have no program.
    if (program === undefined) return
    const { compiler } = program
    const { templateTypeChecker: checker, sourceFileValidator } = compiler.compilation ?? {}
    const describe = (diagnostics) => diagnostics.map((d) => this.templateDiagnostic(d))
    const structural = checker && describe(compiler.getNonTemplateDiagnostics())
    // It may not have come this far.
    if (checker !== undefined && !checker.isComplete && this.fatal === null) {
      checker.generateAllTypeCheckBlocks()
    }
    const fatal = this.fatal && this.templateDiagnostic(this.fatal.toDiagnostic())
    const wasChecked = checker !== undefined && fatal === null
    const sources = wasChecked ? this.sources(checker) : []
    this.cases.push({
      name: this.title,
      disk: this.disk(),
      shims: wasChecked ? this.shims(checker) : [],
      sources,
      structural,
      fatal,
      // What the rules for source files report, which need more than the check files.
      validation:
        fatal === null &&
        sourceFileValidator &&
        program
          .getTsProgram()
          .getSourceFiles()
          .flatMap((file) => describe(sourceFileValidator.getDiagnosticsForFile(file) ?? [])),
      exitCode: this.exitCodeFromResult(diagnostics),
      all: diagnostics.map((d) => this.describer.diagnostic(d)),
      output: this.formatDiagnostics(diagnostics, {
        getCurrentDirectory: () => options.basePath,
        getCanonicalFileName: (file) => file,
        getNewLine: () => '\n',
      }),
    })
  }

  /** The files that the running spec has written. */
  disk() {
    const files = {}
    const visit = (dir, folder) => {
      for (const [name, entry] of Object.entries(folder)) {
        const file = dir + name
        if (typeof entry === 'string') files[file] = entry
        else if (!(entry instanceof Uint8Array)) visit(`${file}/`, entry)
      }
    }
    const root = this.files.getFileSystem().dump()
    visit('/', root['/'] ?? root)
    return files
  }
}

module.exports = { CaseRecorder }
