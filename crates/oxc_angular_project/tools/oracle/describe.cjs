/**
 * The JSON form of what ngtsc knows about the classes of a project.
 *
 * `../../tests/support/describe.rs` writes the same form from this crate's records. All lists are
 * in the order in which upstream iterates; objects are sorted by key where they are written.
 *
 * A class is `<file>#<name>`, or `<file>#<name>@<start>` if its file declares the name twice. A
 * reference to one adds how it was reached: ` via <specifier>` for `bestGuessOwningModule`, ` ambient`
 * for a global, ` synthetic` for a reference that no expression names (the class of a
 * `ModuleWithProviders`, or of a `forwardRef`). All offsets are UTF-16 units.
 */
const { ts } = require('../../../oxc_angular_tcb/tools/oracle/upstream.cjs')

/** Prints a node as the check files have it. */
const printer = ts.createPrinter()
const print = (node) => printer.printNode(ts.EmitHint.Unspecified, node, node.getSourceFile())

const list = (values) => (values ? [...values] : null)
const orNull = (value) => value ?? null

/** Leaves out what is `null` or `false`, which is most of the metadata. */
const compact = (object) =>
  Object.fromEntries(
    Object.entries(object).filter(([, value]) => value !== null && value !== false),
  )

class Describer {
  /** @param {(file: string) => string} relative a name that does not depend on this machine */
  constructor(relative, reflector) {
    this.relative = relative
    this.reflector = reflector
    /** The classes that were named, by their node. */
    this.keys = new Map()
    /** How often a file declares a name. */
    this.names = new Map()
  }

  key(node) {
    if (this.keys.has(node)) return this.keys.get(node)
    const file = node.getSourceFile()
    if (!this.names.has(file)) {
      const counts = new Map()
      const visit = (child) => {
        if (ts.isClassDeclaration(child) && child.name) {
          counts.set(child.name.text, (counts.get(child.name.text) ?? 0) + 1)
        }
        ts.forEachChild(child, visit)
      }
      visit(file)
      this.names.set(file, counts)
    }
    const name = node.name?.text ?? ts.SyntaxKind[node.kind]
    const twice = (this.names.get(file).get(name) ?? 0) > 1
    const key = `${this.relative(file.fileName)}#${name}${twice ? `@${node.getStart()}` : ''}`
    this.keys.set(node, key)
    return key
  }

  ref(ref) {
    const via = ref.isAmbient ? ' ambient' : ref.ownedByModuleGuess
    return [
      this.key(ref.node),
      ref.isAmbient ? ' ambient' : via === null ? '' : ` via ${via}`,
      ref.synthetic ? ' synthetic' : '',
    ].join('')
  }

  refs(refs) {
    return refs ? refs.map((ref) => this.ref(ref)) : null
  }

  span(node) {
    return node ? [node.getStart(), node.getEnd()] : null
  }

  /** The references in a type, by the text that names them: `T` is `param`, unresolved is null. */
  typeReferences(type, parameters) {
    const found = {}
    const visit = (node) => {
      if (ts.isTypeReferenceNode(node)) {
        const target = ts.isIdentifier(node.typeName) ? node.typeName : node.typeName.right
        const declaration = this.reflector.getDeclarationOfIdentifier(target)
        const name = node.typeName.getText()
        if (declaration === null || declaration.node === null) found[name] = null
        else if (parameters.includes(declaration.node)) found[name] = 'param'
        else {
          const { viaModule } = declaration
          const via =
            typeof viaModule === 'string' ? ` via ${viaModule}` : viaModule ? ' ambient' : ''
          found[name] = `${this.key(declaration.node)}${via}`
        }
      }
      ts.forEachChild(node, visit)
    }
    if (type) visit(type)
    return found
  }

  typeParameters(node) {
    if (!node.typeParameters?.length) return null
    const parameters = [...node.typeParameters]
    return parameters.map((parameter) => ({
      name: parameter.name.text,
      text: print(parameter),
      references: {
        ...this.typeReferences(parameter.constraint, parameters),
        ...this.typeReferences(parameter.default, parameters),
      },
    }))
  }

  /** Where the class is. Upstream reads these from the node. */
  declaration(node) {
    return compact({
      // `pos` names an inline block, a type constructor is written before `end`.
      pos: node.pos,
      span: this.span(node),
      name: this.span(node.name),
      typeParameters: this.typeParameters(node),
    })
  }

  inputs(inputs) {
    return [...inputs].map((input) =>
      compact({
        class: input.classPropertyName,
        binding: input.bindingPropertyName,
        required: input.required,
        signal: input.isSignal,
        transform: input.transform && this.transform(input.transform),
      }),
    )
  }

  /** The type of an input's transform: its text, or its kind if it is not written anywhere. */
  transform({ type: { node, ownedByModuleGuess } }) {
    const isWritten = node.pos >= 0
    return {
      type: isWritten ? print(node) : ts.SyntaxKind[node.kind],
      in: isWritten ? this.relative(node.getSourceFile().fileName) : null,
      via: orNull(ownedByModuleGuess),
      references: isWritten ? this.typeReferences(node, []) : {},
    }
  }

  outputs(outputs) {
    return [...outputs].map((output) => [output.classPropertyName, output.bindingPropertyName])
  }

  directive(meta) {
    return {
      name: meta.name,
      isComponent: meta.isComponent,
      selector: meta.selector,
      exportAs: meta.exportAs,
      isStandalone: meta.isStandalone,
      isSignal: meta.isSignal,
      isStructural: meta.isStructural,
      isPoisoned: meta.isPoisoned,
      isGeneric: meta.isGeneric,
      baseClass:
        meta.baseClass === null || meta.baseClass === 'dynamic'
          ? meta.baseClass
          : this.ref(meta.baseClass),
      inputs: this.inputs(meta.inputs),
      inputFieldNamesFromMetadataArray: list(meta.inputFieldNamesFromMetadataArray),
      outputs: this.outputs(meta.outputs),
      queries: meta.queries,
      hostDirectives:
        meta.hostDirectives?.map((host) => ({
          directive: this.ref(host.directive),
          isForwardReference: host.isForwardReference,
          inputs: orNull(host.inputs),
          outputs: orNull(host.outputs),
        })) ?? null,
      ngTemplateGuards: meta.ngTemplateGuards.map(({ inputName, type }) => [inputName, type]),
      hasNgTemplateContextGuard: meta.hasNgTemplateContextGuard,
      hasNgFieldDirective: meta.ref.node.members.some(
        (member) =>
          ts.isPropertyDeclaration(member) &&
          ts.isComputedPropertyName(member.name) &&
          ts.isIdentifier(member.name.expression) &&
          member.name.expression.text === 'ɵNgFieldDirective',
      ),
      coercedInputFields: [...meta.coercedInputFields],
      restrictedInputFields: [...meta.restrictedInputFields],
      stringLiteralInputFields: [...meta.stringLiteralInputFields],
      undeclaredInputFields: [...meta.undeclaredInputFields],
      publicMethods: [...meta.publicMethods],
      imports: this.refs(meta.imports),
      rawImports: this.span(meta.rawImports),
      foreignImports: meta.foreignImports?.map(({ name }) => name) ?? null,
      deferredImports: this.refs(meta.deferredImports),
      deferredImportsByBlock: meta.deferredImportsByBlock
        ? [...meta.deferredImportsByBlock].map(([block, refs]) => [block, this.refs(refs)])
        : null,
      schemas: meta.schemas?.map(({ name }) => name) ?? null,
      animationTriggerNames: meta.animationTriggerNames
        ? {
            includesDynamicAnimations: meta.animationTriggerNames.includesDynamicAnimations,
            staticTriggerNames: [...meta.animationTriggerNames.staticTriggerNames],
          }
        : null,
      ngContentSelectors: meta.ngContentSelectors,
      preserveWhitespaces: meta.preserveWhitespaces,
      assumedToExportProviders: meta.assumedToExportProviders,
      selectorlessEnabled: meta.selectorlessEnabled,
      localReferencedSymbols: list(meta.localReferencedSymbols),
      decorator: this.span(meta.decorator),
    }
  }

  /** A node of a host binding: its kind, its value if it is known, and where it is. */
  hostNode(node) {
    if (node === null) return null
    const span = this.sourceSpan(node.sourceSpan)
    return node.kind === 'unspecified' ? [node.kind, span] : [node.kind, node.text, span]
  }

  sourceSpan({ start, end }) {
    return [start.offset, end.offset]
  }

  /** What the analysis of a directive has for its host, template and styles. */
  resources({ hostBindingNodes: host, template, styleUrls, inlineStyles }) {
    const { hostObjectLiteralBindings, hostBindingDecorators, hostListenerDecorators } = host
    const { sourceMapping, declaration, content } = template ?? {}
    const node = declaration?.isInline ? declaration.expression : declaration?.templateUrlExpression
    const kind = sourceMapping?.type
    return {
      literal: hostObjectLiteralBindings.map(({ key, value, sourceSpan }) => ({
        key: this.hostNode(key),
        value: this.hostNode(value),
        span: this.sourceSpan(sourceSpan),
      })),
      bindings: hostBindingDecorators.map((binding) => ({
        member: this.hostNode(binding.memberName),
        memberSpan: this.sourceSpan(binding.memberSpan),
        arguments: binding.arguments.map((argument) => this.hostNode(argument)),
        decorator: this.sourceSpan(binding.decoratorSpan),
      })),
      listeners: hostListenerDecorators.map((listener) => ({
        event: this.hostNode(listener.eventName),
        member: this.hostNode(listener.memberName),
        memberSpan: this.sourceSpan(listener.memberSpan),
        arguments: listener.arguments.map((argument) => this.hostNode(argument)),
        decorator: this.sourceSpan(listener.decoratorSpan),
      })),
      template: node
        ? compact({
            kind,
            span: this.span(node),
            url: declaration.isInline ? null : declaration.templateUrl,
            content: kind === 'indirect' ? content : null,
          })
        : null,
      // Not those that the template has, and not the name of the file that they were found in.
      styleUrls: (styleUrls ?? [])
        .filter(({ source }) => source === 2)
        .map(({ url, expression }) => [url, this.span(expression)]),
      styles: inlineStyles ?? [],
    }
  }

  pipe(meta) {
    return {
      name: meta.name,
      nameExpr: this.span(meta.nameExpr),
      isStandalone: meta.isStandalone,
      // Unknown for a pipe of a declaration file.
      isPure: meta.isPure ?? 'unknown',
      decorator: this.span(meta.decorator),
    }
  }

  ngModule(meta) {
    return {
      declarations: this.refs(meta.declarations),
      imports: this.refs(meta.imports),
      exports: this.refs(meta.exports),
      schemas: meta.schemas.map(({ name }) => name),
      isPoisoned: meta.isPoisoned,
      rawDeclarations: this.span(meta.rawDeclarations),
      rawImports: this.span(meta.rawImports),
      rawExports: this.span(meta.rawExports),
      decorator: this.span(meta.decorator),
      mayDeclareProviders: meta.mayDeclareProviders,
    }
  }

  /** A `ScopeData`. */
  scopeData({ dependencies, isPoisoned }) {
    return { dependencies: dependencies.map(({ ref }) => this.ref(ref)), isPoisoned }
  }

  /** Whether and where a dependency is deferred, unless it is not. */
  deferred({ isExplicitlyDeferred, deferredBlocks }) {
    return isExplicitlyDeferred ? { deferred: list(deferredBlocks) ?? true } : {}
  }

  /** What directs a host directive: the class, and the bindings that are left. */
  matched(meta) {
    return meta.matchSource === 1
      ? {
          class: this.ref(meta.ref),
          inputs: [...meta.inputs].map((b) => [b.classPropertyName, b.bindingPropertyName]),
          outputs: this.outputs(meta.outputs),
        }
      : { class: this.ref(meta.ref), ...this.deferred(meta) }
  }

  typeCheckScope(scope, selectables) {
    return {
      matcher: scope.matcher === null ? null : selectables,
      directives: scope.directives.map((meta) => this.matched(meta)),
      pipes: [...scope.pipes].map(([name, meta]) => ({
        name,
        class: this.ref(meta.ref),
        ...this.deferred(meta),
      })),
      foreign: list(scope.foreignMatcher?.registry.keys()),
      schemas: scope.schemas.map(({ name }) => name),
      isPoisoned: scope.isPoisoned,
      directivesOnHost: scope.directivesOnHost?.map((meta) => this.matched(meta)) ?? null,
    }
  }

  diagnostic({ code, category, file, start, length, messageText, relatedInformation }) {
    return {
      code,
      category,
      file: file ? this.relative(file.fileName) : null,
      start: orNull(start),
      length: orNull(length),
      message: ts.flattenDiagnosticMessageText(messageText, '\n'),
      related: (relatedInformation ?? []).map((related) => ({
        file: related.file ? this.relative(related.file.fileName) : null,
        start: orNull(related.start),
        length: orNull(related.length),
        message: ts.flattenDiagnosticMessageText(related.messageText, '\n'),
      })),
    }
  }
}

module.exports = { compact, Describer }
