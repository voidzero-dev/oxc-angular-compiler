/**
 * Records whole check files: what upstream's `TypeCheckContextImpl` gets for the classes of a pass,
 * what its `ReferenceEmitter` answers, and the texts and diagnostics of `finalize`.
 *
 * `../../tests/contexts/recording.rs` has the format. A spec that makes a `TypeCheckFile` without a
 * context (`tcb()` in upstream's `typecheck/testing`) is a case with the mode `file`.
 */
const { ts } = require('./upstream.cjs')

const TYPECHECK = 'compiler-cli/src/ngtsc/typecheck'

/** `InliningMode`. */
const MODES = ['inline', 'error', 'copy']

/**
 * Prints a node as `tempPrint` does, and calls `visit` for each node in it, with a function that
 * returns the place of a text that ends where the node ends.
 */
function print(node, visit) {
  const writer = ts.createTextWriter('\n')
  const placeOf = (text) => [writer.getTextPos() - text.length, writer.getTextPos()]
  const onEmitNode = (hint, emitted, emit) => {
    emit(hint, emitted)
    visit?.(emitted, placeOf)
  }
  const printer = ts.createPrinter({ removeComments: true }, { onEmitNode })
  printer.writeNode(ts.EmitHint.Unspecified, node, node.getSourceFile(), writer)
  return writer.getText()
}

/** The text of a literal once it is in another file; see upstream's `TypeEmitter`. */
function synthesized(node) {
  const { factory } = ts
  const clone = ts.isStringLiteral(node)
    ? factory.createStringLiteral(node.text)
    : ts.isNumericLiteral(node)
      ? factory.createNumericLiteral(node.text)
      : ts.isBigIntLiteral(node)
        ? factory.createBigIntLiteral(node.text)
        : ts.isNoSubstitutionTemplateLiteral(node)
          ? factory.createNoSubstitutionTemplateLiteral(node.text, node.rawText)
          : factory.createRegularExpressionLiteral(node.text)
  return ts.createPrinter().printNode(ts.EmitHint.Unspecified, clone, node.getSourceFile())
}

const names = (set) => (set ? [...set] : null)

/** A context, or a check file without one: the tables that its calls refer to by index. */
class Case {
  files = []
  classes = []
  references = []
  symbols = []
  directives = []
  calls = []
  genesis = []
  /** The places of what is in the tables. */
  places = new Map()
  /** The places of the symbols, by their declaration and then by their owner. */
  owners = new Map()
  /** The source file that each check file is for. */
  shims = new Map()

  constructor(recorder, mode, config, reflector) {
    Object.assign(this, { recorder, mode, config, reflector })
    this.name = recorder.context
  }

  /** The place of `key` in a table, where `make` puts it. */
  place(table, key, make) {
    if (!this.places.has(key)) {
      // The entry can need others of the same table.
      const place = table.push(null) - 1
      this.places.set(key, place)
      table[place] = make()
    }
    return this.places.get(key)
  }

  file(sourceFile) {
    return this.place(this.files, sourceFile, () => ({
      path: this.recorder.relative(sourceFile.fileName),
      isDeclaration: sourceFile.isDeclarationFile,
    }))
  }

  class(node) {
    return this.place(this.classes, node, () => ({
      file: this.file(node.getSourceFile()),
      name: node.name?.text ?? '',
      pos: node.pos,
      span: [node.getStart(), node.getEnd()],
      nameSpan: node.name ? [node.name.getStart(), node.name.getEnd()] : null,
      typeParameters: (node.typeParameters ?? []).map((parameter) => ({
        name: parameter.name.text,
        modifiers: (parameter.modifiers ?? []).map((modifier) => `${print(modifier)} `).join(''),
        constraint: this.type(parameter.constraint, node.typeParameters),
        default: this.type(parameter.default, node.typeParameters),
      })),
    }))
  }

  reference(ref) {
    return this.place(this.references, ref, () => ({ class: this.class(ref.node), answers: [] }))
  }

  /** A type: its text, and the names and literals in it that can be others in another file. */
  type(node, parameters, viaModule = null) {
    if (node === undefined) return null
    const type = { text: '', names: [], literals: [], isIneligible: false }
    type.text = print(node, (child, placeOf) => {
      type.isIneligible ||= ts.isImportTypeNode(child)
      if (ts.isLiteralExpression(child)) {
        type.literals.push([...placeOf(print(child)), synthesized(child)])
      } else if (ts.isTypeReferenceNode(child.parent ?? child) && child.parent.typeName === child) {
        type.names.push([...placeOf(print(child)), this.symbol(child, parameters, viaModule)])
      }
    })
    return type
  }

  /** What a name in a type leads to (`TypeParameterEmitter.resolveTypeReference`). */
  symbol(name, parameters, viaModule) {
    const target = ts.isIdentifier(name) ? name : name.right
    const declaration = this.reflector.getDeclarationOfIdentifier(target)
    const node = declaration?.node ?? null
    if (node === null) return this.place(this.symbols, 'unresolved', () => ({}))
    if (parameters?.includes(node)) {
      return this.place(this.symbols, node, () => ({ parameter: print(name) }))
    }
    // `AmbientImport` is an object, and the specifier of a module a string.
    const owner = declaration.viaModule ?? viaModule?.specifier ?? null
    if (!this.owners.has(node)) this.owners.set(node, new Map())
    const places = this.owners.get(node)
    if (!places.has(owner)) places.set(owner, this.symbols.push({ answers: [] }) - 1)
    return places.get(owner)
  }

  /** The type of a transform. `unknown` is a node that no file has. */
  transform({ node, bestGuessOwningModule }) {
    return node.pos < 0 ? { text: print(node) } : this.type(node, null, bestGuessOwningModule)
  }

  /** The metadata of a directive before it is adapted. */
  directive(meta) {
    return this.place(this.directives, meta, () => ({
      ref: this.reference(meta.ref),
      selector: meta.selector,
      isComponent: meta.isComponent,
      isStandalone: meta.isStandalone,
      isStructural: meta.isStructural,
      // The specs give type parameters to classes that they do not say to be generic.
      isNotGeneric: !meta.isGeneric && meta.ref.node.typeParameters !== undefined,
      isHostDirective: meta.matchSource === 1,
      isExplicitlyDeferred: meta.isExplicitlyDeferred,
      deferredBlocks: names(meta.deferredBlocks),
      exportAs: meta.exportAs,
      inputs: this.inputs(meta.inputs),
      outputs: [...meta.outputs].map((o) => [o.classPropertyName, o.bindingPropertyName]),
      preserveWhitespaces: meta.preserveWhitespaces,
      ngContentSelectors: meta.ngContentSelectors,
      animationTriggerNames: meta.animationTriggerNames,
      ngTemplateGuards: meta.ngTemplateGuards.map(({ inputName, type }) => [inputName, type]),
      hasNgTemplateContextGuard: meta.hasNgTemplateContextGuard,
      hasNgFieldDirective: (meta.ref.node.members ?? []).some(
        (member) =>
          ts.isPropertyDeclaration(member) &&
          ts.isComputedPropertyName(member.name) &&
          ts.isIdentifier(member.name.expression) &&
          member.name.expression.text === 'ɵNgFieldDirective',
      ),
      coercedInputFields: names(meta.coercedInputFields),
      restrictedInputFields: names(meta.restrictedInputFields),
      stringLiteralInputFields: names(meta.stringLiteralInputFields),
      undeclaredInputFields: names(meta.undeclaredInputFields),
      publicMethods: names(meta.publicMethods),
    }))
  }

  inputs(inputs) {
    return [...inputs].map((input) => ({
      class: input.classPropertyName,
      binding: input.bindingPropertyName,
      required: input.required,
      signal: input.isSignal,
      transform: input.transform
        ? this.transform(input.transform.type)
        : input.transformType && { text: input.transformType },
    }))
  }

  /** A `TemplateSourceMapping`: where the template of a component of a project is. */
  mapping({ type, node, templateUrl }) {
    if (type === 'direct') return { type }
    const file = type === 'external' ? this.recorder.relative(templateUrl) : undefined
    return { type, node: [node.getStart(), node.getEnd()], file }
  }

  /** Records a call of `addDirective` or `addTypeCheckBlock`. */
  addDirective(ref, binder, target, meta) {
    const { directiveMatcher: matcher, foreignComponentMatcher: foreign } = binder
    const { nodes, host } = target
    const groups = (entries) =>
      entries.map(([name, group]) => [name, group.map((dir) => this.directive(dir))])
    const template = this.recorder.template(nodes)
    const hostElement = host ? this.recorder.host(host.node) : null
    // A template that was not parsed by `parseTemplate`, or an element that was made by a spec.
    if (template === undefined || hostElement === undefined) throw new Error('Unknown nodes')
    this.calls.push({
      ref: this.reference(ref),
      matcher:
        matcher &&
        (matcher.registry === undefined
          ? [
              'selectors',
              groups((matcher.selectables ?? []).map(([parsed, group]) => [parsed.source, group])),
            ]
          : ['names', groups([...matcher.registry])]),
      foreign: [...(foreign?.registry.keys() ?? [])],
      template,
      mapping: target.mapping && this.mapping(target.mapping),
      parseErrors: (target.parseErrors ?? []).map(({ msg, span }) => [
        this.recorder.relativeText?.(msg) ?? msg,
        span.start.offset,
        span.end.offset,
      ]),
      host: hostElement,
      hostDirectives: host?.directives.map((dir) => this.directive(dir)),
      schemas: meta.schemas.map(({ name }) => name),
      pipes: [...(meta.pipes ?? [])].map(([key, pipe]) => ({
        key,
        name: pipe.name,
        ref: this.reference(pipe.ref),
        isExplicitlyDeferred: pipe.isExplicitlyDeferred,
        deferredBlocks: names(pipe.deferredBlocks),
      })),
      isStandalone: meta.isStandalone,
      preserveWhitespaces: meta.preserveWhitespaces,
    })
  }

  /** Records what the emitter answers. `into` is the source file whose check file asks. */
  answer(ref, context, into, flags, answer) {
    const known = this.places.get(ref)
    const symbols = this.owners.get(ref.node)
    const owner = ref.isAmbient ? this.recorder.AmbientImport : ref.ownedByModuleGuess
    const target = known === undefined ? this.symbols[symbols?.get(owner)] : this.references[known]
    if (target === undefined) throw new Error(`Unknown reference to ${ref.debugName}`)
    const isSource = this.places.has(context)
    const file = this.file(isSource ? context : (this.shims.get(context.fileName) ?? into))
    const place = [file, isSource ? 'source' : 'check', flags]
    const isKnown = ([known]) => String(known) === String(place)
    if (!target.answers.some(isKnown)) target.answers.push([place, answer])
  }

  finish(updates) {
    const { name, mode, config, files, classes, references, symbols, directives, calls } = this
    // The class that a reference to a symbol leads to is not recorded, only what is written.
    const tables = { files, classes, references, symbols, directives, calls }
    const texts = updates.map(([file, text]) => [this.recorder.relative(file), text])
    const recorded = { name, mode, config: { ...config }, ...tables, updates: texts }
    if (this.recorder.copy && !files.some(({ text }) => text !== undefined)) return
    this.recorder.contexts.push({ ...recorded, genesis: this.genesis })
  }
}

/**
 * Adds the recording of whole check files to a `Recorder`. With `copy`, contexts that would edit the
 * sources copy them, and the cases where that makes no difference are left out.
 */
function recordContexts(recorder, { copy }) {
  const { ExternalExpr } = recorder.load('compiler/src/output/output_ast.ts')
  const imports = recorder.load('compiler-cli/src/ngtsc/imports/index.ts')
  const { AmbientImport } = recorder.load('compiler-cli/src/ngtsc/reflection/index.ts')
  const { ReferenceEmitKind, ReferenceEmitter } = imports
  recorder.contexts = []
  recorder.copy = copy
  recorder.AmbientImport = AmbientImport
  const relativeText = (text) => recorder.relativeText?.(text) ?? text
  const messageOf = (text) => relativeText(ts.flattenDiagnosticMessageText(text, '\n'))

  /** The case that is being recorded, with the source file whose class is added. */
  let current = null
  const during = (recorded, sourceFile, run) => {
    const outer = current
    current = { recorded, sourceFile }
    try {
      return run()
    } finally {
      current = outer
    }
  }

  // ------------------------------------------------------------- the references

  const { emit } = ReferenceEmitter.prototype
  ReferenceEmitter.prototype.emit = function (ref, context, flags) {
    const result = emit.call(this, ref, context, flags)
    if (current !== null) {
      const { kind, reason, expression } = result
      const answer =
        kind === ReferenceEmitKind.Failed
          ? { error: relativeText(reason) }
          : expression instanceof ExternalExpr
            ? { module: expression.value.moduleName, name: expression.value.name }
            : { local: print(expression.node) }
      current.recorded.answer(ref, context, current.sourceFile, flags, answer)
    }
    return result
  }

  // ------------------------------------------------------------ the diagnostics

  /** What `makeTemplateDiagnostic` was called with, by its result. */
  const templateDiagnostics = new WeakMap()
  const diagnostic = recorder.load(`${TYPECHECK}/diagnostics/src/diagnostic.ts`)
  const { makeTemplateDiagnostic } = diagnostic
  diagnostic.makeTemplateDiagnostic = (...args) => {
    const result = makeTemplateDiagnostic(...args)
    const [id, , span, category, code, message, related] = args
    templateDiagnostics.set(result, {
      id,
      category,
      code,
      message: messageOf(message),
      span: [span.start.offset, span.end.offset],
      related: related?.map(({ text, start, end, sourceFile }) => ({
        text: messageOf(text),
        span: [start, end],
        file: sourceFile && recorder.relative(sourceFile.fileName),
      })),
    })
    return result
  }
  const describeDiagnostic = (result) => {
    const known = templateDiagnostics.get(result)
    if (known !== undefined) return known
    const { typeCheckId: id, category, code, messageText, start, length } = result
    const place = { span: [start, start + length], isInClass: true }
    return { id, category, code, message: messageOf(messageText), ...place }
  }

  // --------------------------------------------------------------- the contexts

  const { TypeCheckContextImpl } = recorder.load(`${TYPECHECK}/src/context.ts`)
  const { TypeCheckFile } = recorder.load(`${TYPECHECK}/src/type_check_file.ts`)
  const { TypeCheckShimGenerator } = recorder.load(`${TYPECHECK}/src/shim.ts`)
  const context = TypeCheckContextImpl.prototype
  const { addDirective, addInlineTypeCtor, finalize } = context
  const contexts = new Map()

  const caseOf = (pass) => {
    if (!contexts.has(pass)) {
      if (copy && MODES[pass.inlining] === 'inline') pass.inlining = MODES.indexOf('copy')
      const { inlining, config, reflector } = pass
      contexts.set(pass, new Case(recorder, MODES[inlining], config, reflector))
    }
    return contexts.get(pass)
  }

  context.addDirective = function (ref, binder, schemas, template, host, isStandalone) {
    const args = [ref, binder, schemas, template, host, isStandalone]
    if (!this.host.shouldCheckClass(ref.node)) return
    // A spec has an emitter of its own, whose answers are not recorded.
    if (!(this.refEmitter instanceof ReferenceEmitter)) return addDirective.apply(this, args)
    const recorded = caseOf(this)
    const sourceFile = ref.node.getSourceFile()
    recorded.file(sourceFile)
    recorded.shims.set(TypeCheckShimGenerator.shimFor(sourceFile.fileName), sourceFile)
    recorded.addDirective(
      ref,
      binder,
      {
        nodes: template?.nodes,
        parseErrors: template?.parseErrors,
        // A spec can have one without a node.
        mapping: recorder.relativeText && template?.sourceMapping,
        host,
      },
      {
        schemas,
        pipes: template?.pipes,
        isStandalone,
        preserveWhitespaces: template?.preserveWhitespaces,
      },
    )
    during(recorded, sourceFile, () => addDirective.apply(this, args))
  }

  // A spec can also call this one.
  context.addInlineTypeCtor = function (file, sourceFile, ref, meta) {
    if (current === null) {
      const recorded = caseOf(this)
      recorded.file(sourceFile)
      const { fnName, body, fields, coercedInputFields } = meta
      recorded.calls.push({
        ref: recorded.reference(ref),
        typeCtor: {
          fnName,
          body,
          inputs: recorded.inputs(fields.inputs),
          coercedInputFields: names(coercedInputFields),
        },
      })
    }
    return addInlineTypeCtor.call(this, file, sourceFile, ref, meta)
  }

  context.finalize = function () {
    if (!contexts.has(this)) return finalize.call(this)
    const recorded = caseOf(this)
    contexts.delete(this)
    const { host, opMap } = this
    // The code goes into these, so their text is needed.
    for (const sourceFile of opMap.keys()) {
      recorded.files[recorded.file(sourceFile)].text = sourceFile.text
    }
    this.host = Object.create(host, {
      recordShimData: {
        value: (path, data) => {
          const genesis = data.genesisDiagnostics.map(describeDiagnostic)
          recorded.genesis.push([recorder.relative(data.path), genesis])
          host.recordShimData(path, data)
        },
      },
    })
    const updates = during(recorded, null, () => finalize.call(this))
    recorded.finish([...updates].map(([file, { newText }]) => [file, newText]))
    return updates
  }

  // ------------------------------------------------- check files without a context

  const { addTypeCheckBlock, render } = TypeCheckFile.prototype
  const files = new Map()
  const fileOf = (file, reflector) => {
    if (!files.has(file)) files.set(file, new Case(recorder, 'file', file.config, reflector))
    return files.get(file)
  }
  TypeCheckFile.prototype.addTypeCheckBlock = function (ref, meta, schemas, oob, ...rest) {
    const run = () => addTypeCheckBlock.call(this, ref, meta, schemas, oob, ...rest)
    if (current !== null) return run()
    const [behavior, reflector] = rest
    if (behavior !== 0) throw new Error('Upstream has changed: tcb()')
    const recorded = fileOf(this, reflector)
    const { template: nodes, host } = meta.boundTarget.target
    const binder = recorder.binders.get(meta.boundTarget)
    recorded.addDirective(ref, binder, { nodes, host }, meta)
    during(recorded, ref.node.getSourceFile(), run)
  }
  TypeCheckFile.prototype.render = function () {
    const text = render.call(this)
    if (current === null) {
      fileOf(this, null).finish([[this.fileName, text]])
      files.delete(this)
    }
    return text
  }
}

module.exports = { recordContexts }
