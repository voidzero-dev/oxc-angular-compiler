/**
 * Records what upstream's target binder and block generator get and return, while a spec or a
 * compilation runs.
 *
 * A recording has two lists: `bindings`, a call of `R3TargetBinder.bind` each, and `blocks`, a
 * call of `generateTypeCheckBlock` each. `golden.cjs` writes them as golden files; the formats
 * are those of `../../tests/golden.rs` and of `oxc_angular_binder`'s `tests/support/golden.rs`.
 */
const describe = require('./describe.cjs')
const { loadUpstream } = require('./upstream.cjs')

/** Replaces `from`, which must be there once: upstream has changed otherwise. */
function replaceOnce(file, text, from, to) {
  if (text.split(from).length !== 2) throw new Error(`${file} has changed: ${from}`)
  return text.replace(from, () => to)
}

/** The changes to upstream's sources. The other hooks are wrappers set at run time. */
function patch(file, text) {
  switch (file) {
    case 'compiler/src/render3/view/t2_binder.ts':
      // Tell which directive a merged host directive starts from.
      return replaceOnce(
        file,
        text,
        '...directives[0],',
        '...directives[0], mergedFrom: directives[0],',
      )
    case 'compiler-cli/src/ngtsc/typecheck/src/tcb_adapter.ts':
      // See the conversions, which can add imports.
      return replaceOnce(
        file,
        replaceOnce(file, text, 'const convertDir = (', 'const convertDirective = ('),
        '  const originalBoundTarget = ',
        `  const convertDir = (dir: TypeCheckableDirectiveMeta): TcbDirectiveMetadata =>
    (globalThis as any).oracle.convert(dir, env, () => convertDirective(dir));
  const originalBoundTarget = `,
      )
    case 'compiler-cli/src/ngtsc/annotations/directive/src/shared.ts':
      return replaceOnce(
        file,
        text,
        '\nfunction sourceNodeFromTs(',
        '\nexport function sourceNodeFromTs(',
      )
    case 'compiler-cli/src/ngtsc/testing/src/ngp_test_driver.ts':
      // The tests can also run on Angular's own Rust preprocessor, which is not built here.
      return 'export const isNgpTestMode = () => false;'
    case 'compiler-cli/src/ngtsc/testing/src/ngp_emit_normalizer.ts':
      return 'export {}'
  }
  return text
}

const json = (value) => JSON.stringify(value)
const parseSpan = ({ start, end }) => [start.offset, end.offset]

/** Wraps the methods of a class or the functions of a module. */
function wrap(object, name, around) {
  const original = object[name]
  if (typeof original !== 'function') throw new Error(`${name} is no longer there`)
  object[name] = function (...args) {
    return around.call(this, original, ...args)
  }
}

class Recorder {
  constructor(cache) {
    this.load = loadUpstream({ patch, cache })
    /** The name of the running spec, or of the project. */
    this.context = ''
    /** Turns a path into one that does not depend on this machine. */
    this.relative = (path) => path
    this.bindings = []
    this.blocks = []
    /** How each list of template nodes was parsed. */
    this.parsed = new WeakMap()
    /** What each host element was made from. */
    this.hostElements = new WeakMap()
    /** What was recorded for each bound target. */
    this.boundTargets = new WeakMap()
    /** What made each bound target. */
    this.binders = new WeakMap()
    this.current = null
    globalThis.oracle = this
    this.hook()
  }

  hook() {
    const recorder = this
    const template = this.load('compiler/src/render3/view/template.ts')
    wrap(template, 'parseTemplate', function (parse, text, url, options = {}) {
      // For type checking, ngtsc parses without leading trivia. Most specs leave this option out.
      options = { ...options, leadingTriviaChars: [] }
      const result = parse(text, url, options)
      if (!recorder.parsed.has(result.nodes)) recorder.parsed.set(result.nodes, { text, options })
      return result
    })

    const matching = this.load('compiler/src/directive_matching.ts')
    wrap(matching.CssSelector, 'parse', function (parse, selector) {
      const result = parse.call(this, selector)
      result.source = selector
      return result
    })
    wrap(matching.SelectorMatcher.prototype, 'addSelectables', function (add, selectors, context) {
      ;(this.selectables ??= []).push([selectors, context])
      return add.call(this, selectors, context)
    })

    const binder = this.load('compiler/src/render3/view/t2_binder.ts')
    wrap(binder.R3TargetBinder.prototype, 'bind', function (bind, target) {
      const bound = bind.call(this, target)
      recorder.binders.set(bound, this)
      recorder.bound(this, bound)
      return bound
    })

    const hostBindings = this.load('compiler/src/typecheck/host_bindings.ts')
    wrap(hostBindings, 'createHostElement', function (create, ...args) {
      const element = create(...args)
      if (element !== null) recorder.hostElements.set(element, args)
      return element
    })

    const generator = this.load('compiler/src/typecheck/type_check_block.ts')
    wrap(generator, 'generateTypeCheckBlock', function (generate, ...args) {
      return recorder.block(generate, ...args)
    })
    const adapter = this.load('compiler-cli/src/ngtsc/typecheck/src/tcb_adapter.ts')
    wrap(adapter, 'adaptTypeCheckBlockMetadata', function (adapt, ref, meta, ...rest) {
      const directives = new Map()
      recorder.conversions = directives
      const result = adapt(ref, meta, ...rest)
      recorder.adapted = { boundTarget: meta.boundTarget, directives }
      return result
    })
  }

  // ---------------------------------------------------------------- the binder

  /** The JSON form of a template: where it is in its file, and how it was parsed. */
  template(nodes) {
    if (nodes === undefined) return null
    const parsed = this.parsed.get(nodes)
    if (parsed === undefined) return undefined
    const { text, options } = parsed
    const { startPos = 0, endPos = text.length } = options.range ?? {}
    return {
      text: text.slice(startPos, endPos),
      start: startPos,
      literal: options.escapedString ?? false,
      options: {
        preserveWhitespaces: options.preserveWhitespaces ?? false,
        preserveLineEndings: options.preserveLineEndings ?? false,
        blocks: options.enableBlockSyntax ?? true,
        let: options.enableLetSyntax ?? true,
        selectorless: options.enableSelectorless ?? false,
      },
    }
  }

  host(node) {
    const args = this.hostElements.get(node)
    return args && this.hostArguments(args, node.tagNames)
  }

  /** The arguments of `createHostElement`. */
  hostArguments(args, tagNames) {
    const [type, selector, nameSpan, literals, bindings, listeners] = args
    const source = (node) =>
      node && {
        kind: node.kind,
        source: node.source,
        text: node.text,
        span: parseSpan(node.sourceSpan),
      }
    return {
      type,
      selector,
      // Part of the result; the binder's tests make a node without bindings from it.
      tagNames,
      nameSpan: parseSpan(nameSpan),
      literals: literals.map(({ key, value, sourceSpan }) => ({
        key: source(key),
        value: source(value),
        span: parseSpan(sourceSpan),
      })),
      bindings: bindings.map((decorator) => ({
        memberName: source(decorator.memberName),
        memberSpan: parseSpan(decorator.memberSpan),
        arguments: decorator.arguments.map(source),
        decoratorSpan: parseSpan(decorator.decoratorSpan),
      })),
      listeners: listeners.map((decorator) => ({
        eventName: source(decorator.eventName),
        memberName: source(decorator.memberName),
        memberSpan: parseSpan(decorator.memberSpan),
        arguments: decorator.arguments.map(source),
        decoratorSpan: parseSpan(decorator.decoratorSpan),
      })),
    }
  }

  /** The fields of `DirectiveMeta`, which is all the binder may read. */
  directive(dir) {
    // `findMatchingDirectivesAndPipes` makes directives of a selector only.
    const mapping = (bindings) =>
      Symbol.iterator in bindings
        ? [...bindings].map((b) => [b.classPropertyName, b.bindingPropertyName, b.isSignal])
        : []
    return {
      name: dir.name ?? '',
      key: this.relative(dir.ref?.key ?? ''),
      selector: dir.selector,
      isComponent: dir.isComponent ?? false,
      isStructural: dir.isStructural ?? false,
      isHostDirective: dir.matchSource === 1,
      exportAs: dir.exportAs,
      inputs: mapping(dir.inputs),
      outputs: mapping(dir.outputs),
      preserveWhitespaces: dir.preserveWhitespaces ?? false,
      ngContentSelectors: dir.ngContentSelectors ?? null,
      animationTriggerNames: dir.animationTriggerNames ?? null,
    }
  }

  /** Records a call of `bind`. */
  bound(binder, bound) {
    const { template, host } = bound.target
    const directives = []
    const instances = new Map()
    const instance = (dir) => {
      if (!instances.has(dir)) {
        instances.set(dir, directives.length)
        directives.push(this.directive(dir))
      }
      return instances.get(dir)
    }

    const { directiveMatcher, foreignComponentMatcher } = binder
    let matcher = null
    if (directiveMatcher?.registry !== undefined) {
      matcher = [
        'names',
        [...directiveMatcher.registry].map(([name, dirs]) => [name, dirs.map(instance)]),
      ]
    } else if (directiveMatcher !== null) {
      const selectables = directiveMatcher.selectables ?? []
      if (selectables.some(([selectors]) => selectors.source === undefined)) return
      matcher = [
        'selectors',
        selectables.map(([selectors, dirs]) => [selectors.source, dirs.map(instance)]),
      ]
    }
    const record = {
      name: this.context,
      template: this.template(template),
      host: host === undefined ? null : this.host(host.node),
      hostDirectives: host?.directives.map(instance) ?? [],
      directives,
      matcher,
      foreign: [...(foreignComponentMatcher?.registry.keys() ?? [])],
    }
    // A template that was not parsed by `parseTemplate`, or made by a test.
    if (record.template === undefined || record.host === undefined) return

    const name = (dir) => {
      const at = instances.get(dir)
      if (at !== undefined) return `${dir.name ?? ''}#${at}`
      const bindings = (mapping) =>
        [...mapping].map((b) => `${b.classPropertyName}:${b.bindingPropertyName}`).join()
      return `${name(dir.mergedFrom)}+{${bindings(dir.inputs)}|${bindings(dir.outputs)}}`
    }
    record.directiveName = name
    // The two private maps list the expressions the binder found something for.
    record.expect = describe.boundTarget(
      bound,
      [...bound.exprTargets.keys(), ...bound.pipes.keys()],
      name,
    )
    record.tree = describe.tree(template)
    record.hostTree = describe.tree(undefined, host?.node)
    this.boundTargets.set(bound, record)
    this.bindings.push(record)
  }

  // --------------------------------------------------------- the block generator

  reference(ref) {
    return {
      name: ref.name,
      moduleName: ref.moduleName,
      isLocal: ref.isLocal,
      unexportedDiagnostic: ref.unexportedDiagnostic && this.relative(ref.unexportedDiagnostic),
      key: this.relative(ref.key),
      nodeNameSpan: ref.nodeNameSpan ? [ref.nodeNameSpan.start, ref.nodeNameSpan.end] : null,
      nodeFilePath: ref.nodeFilePath ? this.relative(ref.nodeFilePath) : null,
    }
  }

  /** The fields that `TcbDirectiveMetadata` adds to `DirectiveMeta`. */
  tcbDirective(dir) {
    return {
      ref: this.reference(dir.ref),
      isGeneric: dir.isGeneric,
      isStandalone: dir.isStandalone,
      isExplicitlyDeferred: dir.isExplicitlyDeferred,
      deferredBlocks: dir.deferredBlocks ? [...dir.deferredBlocks] : null,
      typeParameters: dir.typeParameters,
      requiresInlineTypeCtor: dir.requiresInlineTypeCtor,
      ngTemplateGuards: dir.ngTemplateGuards.map(({ inputName, type }) => [inputName, type]),
      hasNgTemplateContextGuard: dir.hasNgTemplateContextGuard,
      hasNgFieldDirective: dir.hasNgFieldDirective,
      requiredInputs: [...dir.inputs].filter((i) => i.required).map((i) => i.classPropertyName),
      transformTypes: [...dir.inputs]
        .filter((i) => i.transformType !== undefined)
        .map((i) => [i.classPropertyName, i.transformType]),
      coercedInputFields: [...dir.coercedInputFields],
      restrictedInputFields: [...dir.restrictedInputFields],
      stringLiteralInputFields: [...dir.stringLiteralInputFields],
      undeclaredInputFields: [...dir.undeclaredInputFields],
      publicMethods: [...dir.publicMethods],
    }
  }

  /** Counts what an environment has made, to see which requests changed it. */
  environmentState({ importManager, nextIds }) {
    let imports = importManager.reuseSourceFileImportsTracker.updatedImports.size
    for (const file of importManager.newImports.values()) {
      imports += file.namespaceImports.size + file.sideEffectImports.size
      for (const names of file.namedImports.values()) imports += names.length
    }
    return `${imports}/${nextIds.pipeInst}/${nextIds.typeCtor}`
  }

  /** Runs a request to an environment and notes it if the environment changed. */
  request(env, label, run) {
    const before = this.environmentState(env)
    const result = run()
    if (this.current?.env === env && this.environmentState(env) !== before) {
      const { changes } = this.current.record.env
      // The Rust tests take the first request of a label for the one that makes the change.
      if (changes.includes(label)) throw new Error(`${label} changed the environment twice`)
      changes.push(label)
    }
    return result
  }

  /** Called for `convertDir` of the adapter; see `patch`. */
  convert(dir, env, run) {
    const name = this.current?.record.binding.directiveName(dir)
    return this.request(env, `directive ${name}`, () => {
      const converted = run()
      this.conversions.set(converted, dir)
      return converted
    })
  }

  /** Records a call of `generateTypeCheckBlock`. */
  block(generate, env, component, functionName, meta, schemaChecker, oobRecorder) {
    const { boundTarget, directives: conversions } = this.adapted
    const binding = this.boundTargets.get(boundTarget)
    if (binding === undefined) {
      return generate(env, component, functionName, meta, schemaChecker, oobRecorder)
    }
    const { directiveName } = binding
    binding.isTypeChecked = true
    const record = {
      name: this.context,
      function: functionName,
      id: meta.id,
      component: {
        ref: this.reference(component.ref),
        typeParameters: component.typeParameters,
        typeArguments: component.typeArguments,
      },
      config: { ...env.config },
      schemas: meta.schemas.map(({ name }) => name),
      isStandalone: meta.isStandalone,
      preserveWhitespaces: meta.preserveWhitespaces,
      pipes: [...(meta.pipes ?? [])].map(([name, pipe]) => ({
        name,
        ref: this.reference(pipe.ref),
        isExplicitlyDeferred: pipe.isExplicitlyDeferred,
        deferredBlocks: pipe.deferredBlocks ? [...pipe.deferredBlocks] : null,
      })),
      env: { references: {}, symbols: {}, pipes: {}, constructors: {}, prelude: [], changes: [] },
      schemaCalls: [],
      outOfBand: [],
      binding,
    }
    const { env: answers } = record
    const answer = (table, key, expression) => {
      const printed = expression.print()
      if ((table[key] ??= printed) !== printed) throw new Error(`${key} has two texts`)
      return expression
    }
    const wrapped = Object.create(env, {
      referenceTcbValue: {
        value: (ref) => {
          const key = this.relative(ref.key)
          const run = () => env.referenceTcbValue(ref)
          return answer(answers.references, key, this.request(env, `reference ${key}`, run))
        },
      },
      referenceExternalSymbol: {
        value: (module, name) => {
          const key = `${module}#${name}`
          const run = () => env.referenceExternalSymbol(module, name)
          return answer(answers.symbols, key, this.request(env, `symbol ${key}`, run))
        },
      },
      pipeInst: {
        value: (pipe) => {
          const key = this.relative(pipe.ref.key)
          return answer(
            answers.pipes,
            key,
            this.request(env, `pipe ${key}`, () => env.pipeInst(pipe)),
          )
        },
      },
      typeCtorFor: {
        value: (dir) => {
          const key = this.relative(dir.ref.key)
          const run = () => env.typeCtorFor(dir)
          return answer(answers.constructors, key, this.request(env, `constructor ${key}`, run))
        },
      },
      getPreludeStatements: {
        value: () => {
          const statements = env.getPreludeStatements()
          answers.prelude.push(statements.map((statement) => statement.print()))
          return statements
        },
      },
    })

    const name = (value) => directiveName(conversions.get(value))
    const argument = (value) => {
      if (value === null || value === undefined) return null
      if (typeof value !== 'object') return value
      if (conversions.has(value)) return name(value)
      if (value instanceof Set) return [...value].map(argument)
      if (Array.isArray(value)) return value.map(argument)
      if ('nameSpan' in value && 'receiver' in value) return describe.expressionName(value)
      if (value.sourceSpan?.start?.offset !== undefined) return describe.nodeName(value)
      if (value.sourceSpan !== undefined) return describe.expressionName(value)
      if (value.start?.offset !== undefined) return describe.span(value)
      if ('key' in value && 'isLocal' in value) return this.relative(value.key)
      if (typeof value.name === 'string' && Object.keys(value).length === 1) return value.name
      if (typeof value.name === 'string') return value.name
      throw new Error(`No text form of ${json(value)}`)
    }
    const watch = (object, calls) =>
      new Proxy(object, {
        get(target, key) {
          const member = Reflect.get(target, key, target)
          if (typeof member !== 'function') return member
          return (...args) => {
            // The first argument is the block's id.
            calls.push([key, ...args.slice(1).map(argument)])
            return member.apply(target, args)
          }
        },
      })

    const outer = this.current
    this.current = { env, record }
    try {
      record.text = generate(
        wrapped,
        component,
        functionName,
        meta,
        watch(schemaChecker, record.schemaCalls),
        watch(oobRecorder, record.outOfBand),
      )
    } finally {
      this.current = outer
    }
    record.tcbDirectives = [...conversions].map(([converted, dir]) => [
      directiveName(dir),
      this.tcbDirective(converted),
    ])
    this.blocks.push(record)
    return record.text
  }
}

module.exports = { Recorder }
