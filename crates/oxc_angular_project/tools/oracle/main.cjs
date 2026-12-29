/**
 * The oracle of the project index: runs Angular's own compiler (the sources of the submodule) on a
 * project and writes what it knows about each class, the scope of each component and the code it
 * generates for type checking.
 *
 *     node crates/oxc_angular_project/tools/oracle/main.cjs fixtures [<name> ...]
 *     node crates/oxc_angular_project/tools/oracle/main.cjs project <tsconfig> --out <file> [options]
 *
 * `fixtures` writes `tests/golden/<name>.json` for the projects in `tests/fixtures`. `project` does
 * it for any project. Options:
 *
 *     --lenient       read stylesheets as empty, for projects whose Sass is not compiled
 *     --packages      record the files that only packages import too. An application needs it to be
 *                     compared from its files: the NgModules of a package can be in such a file
 *     --part <name>   write only these parts (repeatable); see the format in `tests/golden.rs`
 *     --shims <file>  compare the generated files with those of another ngtsc: a JSON object of file
 *                     names and texts
 *
 * Needs `pnpm install` and the submodule. File names are relative to the project's root, which is
 * the directory of the tsconfig, for the fixtures that of all fixtures. For a package they start at
 * the last `node_modules`, and a file of TypeScript's library is `lib`.
 */
const fs = require('node:fs')
const os = require('node:os')
const path = require('node:path')
const { parseArgs } = require('node:util')

const { loadUpstream, ts } = require('../../../oxc_angular_tcb/tools/oracle/upstream.cjs')
const { compact, Describer } = require('./describe.cjs')

const CACHE = path.join(os.tmpdir(), 'oxc-angular-project-oracle')
const TESTS = path.resolve(__dirname, '../../tests')
const NGTSC = 'compiler-cli/src/ngtsc'

const load = loadUpstream({ patch: (_, text) => text, cache: CACHE })
const ng = load('compiler-cli/index.ts')
const { CssSelector, SelectorMatcher } = load('compiler/src/directive_matching.ts')
const { ImportFlags, ReferenceEmitKind } = load(`${NGTSC}/imports/index.ts`)
const { ExternalExpr } = load('compiler/src/output/output_ast.ts')
const { TypeCheckShimGenerator } = load(`${NGTSC}/typecheck/src/shim.ts`)
const { requiresInlineTypeCtor } = load(`${NGTSC}/typecheck/src/type_constructor.ts`)
const { InliningMode } = load(`${NGTSC}/program_driver/index.ts`)

const PLACEHOLDER = 'export const USED_FOR_NG_TYPE_CHECKING = true;'
const TYPES =
  ImportFlags.NoAliasing | ImportFlags.AllowTypeImports | ImportFlags.AllowRelativeDtsImports

/** Remembers what is added to a matcher, which keeps it split into the parts of the selectors. */
const selectables = new WeakMap()
const { addSelectables } = SelectorMatcher.prototype
SelectorMatcher.prototype.addSelectables = function (selectors, group) {
  if (!selectables.has(this)) selectables.set(this, [])
  selectables.get(this).push(group)
  return addSelectables.call(this, selectors, group)
}
if (typeof CssSelector.parse !== 'function') throw new Error('Upstream has changed: CssSelector')

/** An object with its keys in order, so that a recording has one text. */
const sorted = (entries) =>
  Object.fromEntries([...entries].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)))

function createProgram(tsconfig, lenient, inlining) {
  const { options, rootNames, errors } = ng.readConfiguration(tsconfig)
  if (errors.length > 0) throw new Error(ts.formatDiagnostics(errors, ts.createCompilerHost({})))
  const host = ng.createCompilerHost({ options })
  if (lenient) {
    host.resourceNameToFileName = (url, from) => path.resolve(path.dirname(from), url)
    host.readResource = (file) => (/\.s?css$/.test(file) ? '' : fs.readFileSync(file, 'utf8'))
  }
  const program = new ng.NgtscProgram(rootNames, options, host)
  const driver = program.compiler.programDriver.delegate ?? program.compiler.programDriver
  if (driver.inliningMode === undefined) throw new Error('Upstream has changed: inliningMode')
  driver.inliningMode = inlining
  return { program, options }
}

/** The files that type checking adds or changes. */
function checkFiles(program) {
  const before = new Map(
    program
      .getTsProgram()
      .getSourceFiles()
      .map((file) => [file.fileName, file.text]),
  )
  const files = program.compiler.programDriver.getProgram().getSourceFiles()
  return new Map(
    files
      .filter(({ fileName, text }) => text !== PLACEHOLDER && before.get(fileName) !== text)
      .map(({ fileName, text }) => [fileName, text]),
  )
}

function record(tsconfig, { root, lenient, packages, compare }) {
  const relative = (file) =>
    /\/typescript\/lib\/lib\./.test(file)
      ? 'lib'
      : /\/node_modules\//.test(file)
        ? file.replace(/^.*\/node_modules\//, 'node_modules/')
        : path.relative(root, file)
  /** For messages, which can have a file name anywhere. */
  const relativeText = (text) =>
    text.replaceAll(/[^\s'"(]*\/node_modules\//g, 'node_modules/').replaceAll(`${root}/`, '')

  const { program, options } = createProgram(tsconfig, lenient, InliningMode.InlineOps)
  // Checks the templates; the errors found by the type checker are not recorded.
  program.getNgSemanticDiagnostics()
  const { compiler } = program
  const structural = compiler.getNonTemplateDiagnostics()
  const state = compiler.ensureAnalyzed()
  const { reflector, metaReader, scopeRegistry, typeCheckScopeRegistry, refEmitter } = state
  const { traitCompiler } = state
  const { hostDirectivesResolver, scopeReader } = typeCheckScopeRegistry
  const { dependencyScopeReader } = scopeRegistry
  const [local] = metaReader.readers
  const describer = new Describer(relative, reflector)
  const describeDiagnostic = (diagnostic) => {
    const described = describer.diagnostic(diagnostic)
    described.message = relativeText(described.message)
    for (const related of described.related) related.message = relativeText(related.message)
    return described
  }

  // ----------------------------------------------------------------- the files

  const tsProgram = program.getTsProgram()
  const checker = tsProgram.getTypeChecker()
  const files = []
  const sources = []
  const resolve = (specifier) =>
    tsProgram.getResolvedModuleFromModuleSpecifier(specifier)?.resolvedModule?.resolvedFileName
  const imported = new Set(
    tsProgram
      .getSourceFiles()
      .filter((file) => !file.isDeclarationFile)
      .flatMap((file) => file.imports.filter(ts.isStringLiteral).map(resolve)),
  )
  // What an export names. `export default a.b` is one of its own, unless a file exports `a.b`.
  const leadsTo = (symbol) => {
    const isAlias = (symbol) => symbol.flags & ts.SymbolFlags.Alias
    const target = isAlias(symbol) ? checker.getAliasedSymbol(symbol) : symbol
    if (target.parent?.declarations?.some(ts.isSourceFile)) return target
    const isNamed = ({ declarations: [node] }) =>
      ts.isExportAssignment(node) && ts.isPropertyAccessExpression(node.expression)
    let next = symbol
    while (next && isAlias(next) && !isNamed(next)) next = checker.getImmediateAliasedSymbol(next)
    return next && isAlias(next) ? next : target
  }
  for (const file of tsProgram.getSourceFiles()) {
    const name = relative(file.fileName)
    if (file.fileName.endsWith('.ngtypecheck.ts') || tsProgram.isSourceFileDefaultLibrary(file)) {
      continue
    }
    // The packages of a real project are large. Of the files that only a package imports, what is
    // used is recorded below.
    if (!packages && name.startsWith('node_modules/') && !imported.has(file.fileName)) continue
    if (!file.isDeclarationFile) sources.push(name)
    const imports = file.imports
      .filter(ts.isStringLiteral)
      .map((specifier) => [specifier.text, resolve(specifier)])
      .map(([specifier, target]) => [specifier, target ? relative(target) : null])
    const symbol = checker.getSymbolAtLocation(file)
    // The other names of a file with an `export =` are those that this has, and are only looked up
    // by name. An `export *` has it too, of a JSON file, where nobody can name it.
    const assigned = symbol?.exports?.get('export=')
    const exported = symbol && checker.getExportsOfModule(symbol)
    const exports = symbol
      ? (assigned ? [assigned] : exported.filter((it) => it.name !== 'export=')).map((exported) => {
          const target = leadsTo(exported)
          const declaration = target.valueDeclaration ?? target.declarations?.[0]
          return [
            exported.name,
            declaration === undefined
              ? null
              : ts.isSourceFile(declaration)
                ? relative(declaration.fileName)
                : describer.key(declaration),
          ]
        })
      : null
    files.push([name, { imports: sorted(imports), exports: exports && sorted(exports) }])
  }

  // --------------------------------------------------------------- the classes

  const classes = new Map()
  const queue = []
  const visit = (refs) => queue.push(...refs)
  for (const kind of [0, 1, 2]) {
    for (const node of local.getKnown(kind)) {
      const meta = [local.getDirectiveMetadata, local.getPipeMetadata, local.getNgModuleMetadata][
        kind
      ].call(local, { node })
      queue.push(meta.ref)
    }
  }
  while (queue.length > 0) {
    const ref = queue.shift()
    if (classes.has(ref.node)) continue
    const entry = describer.declaration(ref.node)
    classes.set(ref.node, entry)

    const directive = metaReader.getDirectiveMetadata(ref)
    if (directive !== null) {
      const own = describer.directive(directive)
      entry.directive = compact(own)
      const traits = traitCompiler.recordFor(ref.node)?.traits ?? []
      const trait = traits.find(({ analysis }) => analysis?.hostBindingNodes !== undefined)
      if (trait !== undefined) entry.resources = describer.resources(trait.analysis)
      if (directive.baseClass !== null && directive.baseClass !== 'dynamic') {
        visit([directive.baseClass])
      }
      visit(directive.imports ?? [])
      visit(directive.deferredImports ?? [])
      visit((directive.hostDirectives ?? []).map((host) => host.directive))
      if (directive.selectorlessEnabled) {
        // No list has the names that the template uses. One that is not standalone has no scope.
        const dependencies = scopeReader.getScopeForComponent(ref.node)?.dependencies ?? new Map()
        visit([...dependencies.values()].map((dependency) => dependency.ref))
      }
      // Upstream returns the metadata itself for a class without a base class.
      const flattened = typeCheckScopeRegistry.getTypeCheckDirectiveMetadata(ref)
      if (flattened !== directive) {
        const changed = Object.entries(describer.directive(flattened)).filter(
          ([key, value]) => JSON.stringify(value) !== JSON.stringify(own[key]),
        )
        if (changed.length > 0) entry.flattened = Object.fromEntries(changed)
      }
      if (directive.hostDirectives?.length > 0) {
        entry.resolvedHostDirectives = hostDirectivesResolver
          .resolve(flattened)
          .map((meta) => describer.matched(meta))
      }
    }
    const pipe = metaReader.getPipeMetadata(ref)
    if (pipe !== null) entry.pipe = compact(describer.pipe(pipe))
    const ngModule = metaReader.getNgModuleMetadata(ref)
    if (ngModule !== null) {
      entry.ngModule = compact(describer.ngModule(ngModule))
      visit(ngModule.declarations)
      visit(ngModule.imports)
      visit(ngModule.exports)
      if (local.getNgModuleMetadata(ref) !== null) {
        const scope = scopeRegistry.getScopeOfModule(ref.node)
        entry.scope = scope && {
          compilation: describer.scopeData(scope.compilation),
          exported: describer.scopeData(scope.exported),
          schemas: scope.schemas.map(({ name }) => name),
        }
        if (scope !== null) {
          visit([...scope.compilation.dependencies].map((dep) => dep.ref))
        }
      } else {
        const scope = dependencyScopeReader.resolve(ref)
        entry.scope = scope && { exported: describer.scopeData(scope.exported) }
        visit((scope?.exported.dependencies ?? []).map((dep) => dep.ref))
      }
    }
  }

  // ---------------------------------------------------------------- the scopes

  const scopes = []
  const references = new Map()
  for (const node of local.getKnown(0)) {
    const { ref } = local.getDirectiveMetadata({ node })
    const key = describer.key(node)
    const scope = scopeReader.getScopeForComponent(node)
    const typeCheck = typeCheckScopeRegistry.getTypeCheckScope(ref)
    const { matcher } = typeCheck
    const added = matcher?.registry
      ? [...matcher.registry].map(([name, group]) => [name, group])
      : (selectables.get(matcher) ?? []).map((group) => [null, group])
    scopes.push([
      key,
      {
        // `ComponentScopeKind`
        kind: scope === null ? null : ['ngModule', 'standalone', 'selectorless'][scope.kind],
        ngModule: scope?.ngModule ? describer.key(scope.ngModule) : null,
        ...describer.typeCheckScope(
          typeCheck,
          added.map(([name, group]) => ({
            ...(name === null ? {} : { name }),
            // The last one is the directive of the selector, the others its host directives.
            ...describer.matched(group.at(-1)),
          })),
        ),
      },
    ])

    // What a check file for this class would call the classes of the scope.
    const file = node.getSourceFile()
    if (!references.has(file)) {
      const context = ts.createSourceFile(
        TypeCheckShimGenerator.shimFor(file.fileName),
        PLACEHOLDER,
        ts.ScriptTarget.Latest,
        true,
      )
      references.set(file, { context, names: new Map() })
    }
    const { context, names } = references.get(file)
    const used = [
      ref,
      ...added.flatMap(([, group]) => group.map((meta) => meta.ref)),
      ...(typeCheck.directivesOnHost ?? []).map((meta) => meta.ref),
      ...[...typeCheck.pipes.values()].map((meta) => meta.ref),
    ]
    for (const target of used) {
      const name = describer.ref(target)
      if (names.has(name)) continue
      const emitted = refEmitter.emit(target, context, ImportFlags.NoAliasing)
      const canReferenceType = (type) =>
        refEmitter.emit(type, context, TYPES).kind === ReferenceEmitKind.Success
      names.set(name, {
        ...(emitted.kind === ReferenceEmitKind.Failed
          ? { error: relativeText(emitted.reason) }
          : emitted.expression instanceof ExternalExpr
            ? { module: emitted.expression.value.moduleName, name: emitted.expression.value.name }
            : { local: emitted.expression.node.getText() }),
        requiresInlineTypeCtor: requiresInlineTypeCtor(target.node, reflector, canReferenceType),
      })
    }
  }

  // ----------------------------------------------------------- the check files

  const genesis = []
  for (const { shimData } of state.templateTypeChecker.state.values()) {
    for (const { genesisDiagnostics } of shimData.values()) genesis.push(...genesisDiagnostics)
  }
  const texts = checkFiles(program)
  if (compare !== undefined) compareTexts(texts, compare)

  // The same with each source copied into its check file, where a type has no name outside.
  const copying = createProgram(tsconfig, lenient, InliningMode.CopySourceToTcb).program
  copying.getNgSemanticDiagnostics()
  const copied = [...checkFiles(copying)].filter(([file, text]) => texts.get(file) !== text)

  const named = (entries) => sorted([...entries].map(([file, value]) => [relative(file), value]))
  return {
    options: Object.fromEntries(
      Object.entries(options).filter(([name]) => name.startsWith('strict') || name.startsWith('_')),
    ),
    sources,
    files: sorted(files),
    classes: sorted([...classes].map(([node, entry]) => [describer.key(node), entry])),
    scopes: sorted(scopes),
    references: sorted(
      [...references].map(([file, { names }]) => [relative(file.fileName), sorted(names)]),
    ),
    checkFiles: named(texts),
    copiedCheckFiles: named(copied),
    genesisDiagnostics: genesis.map(describeDiagnostic),
    structuralDiagnostics: structural.map(describeDiagnostic),
  }
}

function compareTexts(ours, file) {
  const others = Object.entries(JSON.parse(fs.readFileSync(file, 'utf8'))).filter(
    ([, text]) => text !== PLACEHOLDER,
  )
  const different = others.filter(([name, text]) => ours.get(name) !== text)
  console.log(`${others.length - different.length} of ${others.length} check files identical`)
  for (const [name] of different.slice(0, 10)) console.log(`different: ${name}`)
  if (different.length > 0) process.exitCode = 1
}

/** One line for each entry of the parts, so that a change to a recording can be read. */
function write(file, recording) {
  const parts = Object.entries(recording).map(([part, value]) => {
    const entries = Array.isArray(value)
      ? value.map((entry) => JSON.stringify(entry))
      : Object.entries(value).map(
          ([key, entry]) => `${JSON.stringify(key)}: ${JSON.stringify(entry)}`,
        )
    const [open, close] = Array.isArray(value) ? '[]' : '{}'
    const text =
      typeof value !== 'object'
        ? JSON.stringify(value)
        : entries.length === 0
          ? open + close
          : `${open}\n${entries.join(',\n')}\n${close}`
    return `${JSON.stringify(part)}: ${text}`
  })
  fs.mkdirSync(path.dirname(file), { recursive: true })
  fs.writeFileSync(file, `{\n${parts.join(',\n')}\n}\n`)
}

function summary(name, recording) {
  const count = (part) => Object.keys(recording[part]).length
  console.log(
    `${name}: ${count('files')} files, ${count('classes')} classes, ${count('scopes')} scopes, ` +
      `${count('checkFiles')} check files (${count('copiedCheckFiles')} differ when copied), ` +
      `${count('structuralDiagnostics')} structural and ${count('genesisDiagnostics')} genesis diagnostics`,
  )
}

const { positionals, values } = parseArgs({
  allowPositionals: true,
  options: {
    out: { type: 'string' },
    lenient: { type: 'boolean', default: false },
    packages: { type: 'boolean', default: false },
    part: { type: 'string', multiple: true },
    shims: { type: 'string' },
  },
})
globalThis.ngDevMode = false
const [command, ...rest] = positionals
if (command === 'fixtures') {
  const root = path.join(TESTS, 'fixtures')
  const hasProject = (name) => fs.existsSync(path.join(root, name, 'tsconfig.json'))
  const names = rest.length > 0 ? rest : fs.readdirSync(root).filter(hasProject)
  for (const name of names.toSorted()) {
    const recording = record(path.join(root, name, 'tsconfig.json'), { root })
    write(path.join(TESTS, `golden/${name}.json`), recording)
    summary(name, recording)
  }
} else if (command === 'project' && rest.length === 1 && values.out) {
  const tsconfig = path.resolve(rest[0])
  const root = path.dirname(tsconfig)
  const recording = record(tsconfig, {
    root,
    lenient: values.lenient,
    packages: values.packages,
    compare: values.shims,
  })
  summary(path.basename(root), recording)
  const { part } = values
  write(
    path.resolve(values.out),
    part
      ? Object.fromEntries(Object.entries(recording).filter(([name]) => part.includes(name)))
      : recording,
  )
} else {
  throw new Error(
    'Expected `fixtures` or `project <tsconfig> --out <file>`; see the head of main.cjs',
  )
}
