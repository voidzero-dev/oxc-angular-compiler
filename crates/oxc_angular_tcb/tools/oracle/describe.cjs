/**
 * Text forms of the objects the target binder and the block generator work with. The Rust test
 * runners print the same (`oxc_angular_binder/tests/support/describe.rs`), so a golden file can be
 * compared as text.
 *
 * Offsets are ngtsc's: UTF-16 units, counted in the file that holds the template.
 */

/** @typedef {{start: number, end: number}} AbsoluteSpan */

const span = (s) =>
  s == null ? '-' : 'fullStart' in s ? `${s.start.offset}-${s.end.offset}` : `${s.start}-${s.end}`
const text = (value) => JSON.stringify(value)
const list = (values) => `[${values.join(' ')}]`

/** The class name of a node, as the Rust enum variant or struct is named. */
const kind = (node) => node.constructor.name

/** Names a template node: `Element(div)@0-25`. */
function nodeName(node) {
  if (node === null || node === undefined) return '-'
  if (Array.isArray(node)) return 'root'
  const name =
    node.componentName ?? (kind(node) === 'HostElement' ? node.tagNames.join() : node.name)
  return `${kind(node)}${name == null || kind(node) === 'Content' ? '' : `(${name})`}@${span(node.sourceSpan)}`
}

/** Unwraps upstream's `ASTWithSource`, which the Rust AST mostly does not have. */
const unwrap = (ast) => (kind(ast) === 'ASTWithSource' ? ast.ast : ast)

/** Names an expression node: `PropertyRead(name)@2-6`. */
function expressionName(ast) {
  if (ast === null || ast === undefined) return '-'
  ast = unwrap(ast)
  return `${kind(ast)}${'name' in ast ? `(${ast.name})` : ''}@${span(ast.sourceSpan)}`
}

/** Prints an expression with the spans the type checker reads. */
function expression(ast) {
  if (ast === null || ast === undefined) return '-'
  ast = unwrap(ast)
  const all = (values) => list(values.map(expression))
  const fields = {
    EmptyExpr: () => [],
    ImplicitReceiver: () => [],
    ThisReceiver: () => [],
    Chain: () => [all(ast.expressions)],
    Conditional: () => [ast.condition, ast.trueExp, ast.falseExp].map(expression),
    PropertyRead: () => [ast.name, `n=${span(ast.nameSpan)}`, expression(ast.receiver)],
    SafePropertyRead: () => [ast.name, `n=${span(ast.nameSpan)}`, expression(ast.receiver)],
    KeyedRead: () => [ast.receiver, ast.key].map(expression),
    SafeKeyedRead: () => [ast.receiver, ast.key].map(expression),
    BindingPipe: () => [
      ast.name,
      `n=${span(ast.nameSpan)}`,
      ast.type === 0 ? 'byName' : 'directly',
      expression(ast.exp),
      all(ast.args),
    ],
    LiteralPrimitive: () => [ast.value === undefined ? 'undefined' : text(ast.value)],
    LiteralArray: () => [all(ast.expressions)],
    LiteralMap: () => [
      list(
        ast.keys.map((key) =>
          key.kind === 'spread'
            ? `...@${span(key.sourceSpan)}`
            : `${text(key.key)}@${span(key.sourceSpan)}${key.quoted ? ' quoted' : ''}${key.isShorthandInitialized ? ' shorthand' : ''}`,
        ),
      ),
      all(ast.values),
    ],
    Interpolation: () => [list(ast.strings.map(text)), all(ast.expressions)],
    Binary: () =>
      [ast.operation, ast.left, ast.right].map((v) => (typeof v === 'string' ? v : expression(v))),
    Unary: () => [ast.operator, ast.isPrefix ? 'prefix' : 'postfix', expression(ast.expr)],
    PrefixNot: () => [expression(ast.expression)],
    TypeofExpression: () => [expression(ast.expression)],
    VoidExpression: () => [expression(ast.expression)],
    NonNullAssert: () => [expression(ast.expression)],
    ParenthesizedExpression: () => [expression(ast.expression)],
    SpreadElement: () => [expression(ast.expression)],
    Call: () => [`a=${span(ast.argumentSpan)}`, expression(ast.receiver), all(ast.args)],
    SafeCall: () => [`a=${span(ast.argumentSpan)}`, expression(ast.receiver), all(ast.args)],
    TemplateLiteral: () => [
      list(ast.elements.map((e) => `${text(e.text)}@${span(e.sourceSpan)}`)),
      all(ast.expressions),
    ],
    TaggedTemplateLiteral: () => [ast.tag, ast.template].map(expression),
    RegularExpressionLiteral: () => [text(ast.body), text(ast.flags)],
    ArrowFunction: () => [
      list(ast.parameters.map((p) => `${p.name}@${span(p.sourceSpan)}`)),
      expression(ast.body),
    ],
  }[kind(ast)]
  if (fields === undefined) throw new Error(`No text form of the expression ${kind(ast)}`)
  return `(${[`${kind(ast)}@${span(ast.sourceSpan)}`, ...fields()].join(' ')})`
}

/**
 * Prints an expression with the span of the text it was parsed from first, for the two that
 * upstream's block generator reads the span of the `ASTWithSource` of.
 */
const withSource = (ast) => `<${span(ast.sourceSpan)}>${expression(ast)}`

const TRIGGERS = ['when', 'idle', 'immediate', 'hover', 'timer', 'interaction', 'viewport', 'never']

/**
 * Prints the parts of a template or a host element that the binder and the block generator read, a line per
 * node: `s` is the source span, `k` the key span, `v` the value span, `b` the start tag or the
 * start of a block, `h` the handler span and `n` the name span.
 */
function tree(nodes, host) {
  const lines = []
  const line = (depth, ...parts) => lines.push('  '.repeat(depth) + parts.join(' '))
  const children = (depth, values) => values.forEach((value) => visit(depth, value))
  const block = (node) =>
    `s=${span(node.sourceSpan)} b=${span(node.startSourceSpan)} n=${span(node.nameSpan)}`

  function visitTriggers(depth, label, triggers) {
    for (const name of TRIGGERS) {
      const trigger = triggers[name]
      if (trigger === undefined) continue
      line(
        depth,
        `${label}:${kind(trigger)}`,
        `s=${span(trigger.sourceSpan)}`,
        `n=${span(trigger.nameSpan)}`,
        ...('reference' in trigger ? [`ref=${trigger.reference ?? '-'}`] : []),
        ...('value' in trigger ? [expression(trigger.value)] : []),
        ...('options' in trigger ? [expression(trigger.options)] : []),
      )
    }
  }

  function visit(depth, node) {
    const type = kind(node)
    switch (type) {
      case 'Text':
        // The value of a text node is only tested for being blank.
        return line(
          depth,
          type,
          `s=${span(node.sourceSpan)}`,
          node.value.trim() === '' ? 'blank' : 'text',
        )
      case 'BoundText':
        return line(depth, type, `s=${span(node.sourceSpan)}`, expression(node.value))
      case 'TextAttribute':
        return line(
          depth,
          type,
          text(node.name),
          text(node.value),
          `s=${span(node.sourceSpan)} k=${span(node.keySpan)} v=${span(node.valueSpan)}`,
        )
      case 'BoundAttribute':
        return line(
          depth,
          type,
          text(node.name),
          `type=${node.type}`,
          `unit=${node.unit ?? '-'}`,
          `s=${span(node.sourceSpan)} k=${span(node.keySpan)} v=${span(node.valueSpan)}`,
          withSource(node.value),
        )
      case 'BoundEvent':
        return line(
          depth,
          type,
          text(node.name),
          `type=${node.type}`,
          `target=${node.target ?? '-'}`,
          `phase=${node.phase ?? '-'}`,
          `s=${span(node.sourceSpan)} k=${span(node.keySpan)} h=${span(node.handlerSpan)}`,
          expression(node.handler),
        )
      case 'Variable':
      case 'Reference':
        return line(
          depth,
          type,
          text(node.name),
          text(node.value),
          `s=${span(node.sourceSpan)} k=${span(node.keySpan)} v=${span(node.valueSpan)}`,
        )
      case 'LetDeclaration':
        return line(
          depth,
          type,
          text(node.name),
          `s=${span(node.sourceSpan)} n=${span(node.nameSpan)} v=${span(node.valueSpan)}`,
          expression(node.value),
        )
      case 'Element':
      case 'Component':
      case 'Directive':
      case 'Template':
      case 'Content': {
        const name = {
          Element: () => `${text(node.name)}${node.isVoid ? ' void' : ''}`,
          Component: () =>
            `${text(node.componentName)} tag=${node.tagName ?? '-'} full=${node.fullName}`,
          Directive: () => text(node.name),
          Template: () => text(node.tagName),
          Content: () => text(node.selector),
        }[type]()
        line(
          depth,
          type,
          name,
          `s=${span(node.sourceSpan)} b=${span(node.startSourceSpan)} e=${span(node.endSourceSpan)}`,
          ...(node.isSelfClosing ? ['selfClosing'] : []),
        )
        for (const key of [
          'attributes',
          'inputs',
          'outputs',
          'directives',
          'templateAttrs',
          'references',
          'variables',
        ]) {
          if (!node[key]?.length) continue
          line(depth + 1, `${key}:`)
          children(depth + 2, node[key])
        }
        return children(depth + 1, node.children ?? [])
      }
      case 'HostElement':
        line(depth, type, list(node.tagNames), `s=${span(node.sourceSpan)}`)
        children(depth + 1, node.bindings)
        return children(depth + 1, node.listeners)
      case 'Icu':
        line(depth, type, `s=${span(node.sourceSpan)}`)
        for (const key of ['vars', 'placeholders']) {
          for (const [name, value] of Object.entries(node[key])) {
            line(depth + 1, `${key}: ${text(name)}`)
            visit(depth + 2, value)
          }
        }
        return
      case 'DeferredBlock':
        line(
          depth,
          type,
          block(node),
          `m=${span(node.mainBlockSpan)}`,
          `name=${node.definedName ?? '-'}`,
        )
        visitTriggers(depth + 1, 'hydrate', node.hydrateTriggers)
        visitTriggers(depth + 1, 'on', node.triggers)
        visitTriggers(depth + 1, 'prefetch', node.prefetchTriggers)
        children(depth + 1, node.children)
        return children(depth, [node.placeholder, node.loading, node.error].filter(Boolean))
      case 'DeferredBlockPlaceholder':
      case 'DeferredBlockLoading':
      case 'DeferredBlockError':
      case 'ForLoopBlockEmpty':
        line(depth, type, block(node))
        return children(depth + 1, node.children)
      case 'ContentBlock':
        line(depth, type, text(node.name), block(node))
        children(depth + 1, node.variables)
        return children(depth + 1, node.children)
      case 'BoundaryBlock':
        line(depth, type, block(node))
        children(depth + 1, node.children)
        return children(depth, node.errorBlocks)
      case 'BoundaryErrorBlock':
        line(depth, type, block(node), expression(node.expression))
        children(depth + 1, node.contextVariables)
        return children(depth + 1, node.children)
      case 'SwitchBlock':
        line(depth, type, block(node), expression(node.expression))
        if (node.exhaustiveCheck) {
          line(
            depth + 1,
            'SwitchExhaustiveCheck',
            block(node.exhaustiveCheck),
            expression(node.exhaustiveCheck.expression),
          )
        }
        return children(depth + 1, node.groups)
      case 'SwitchBlockCaseGroup':
        line(depth, type, block(node))
        for (const c of node.cases)
          line(depth + 1, 'SwitchBlockCase', block(c), expression(c.expression))
        return children(depth + 1, node.children)
      case 'ForLoopBlock':
        line(
          depth,
          type,
          block(node),
          `m=${span(node.mainBlockSpan)}`,
          `t=${span(node.trackKeywordSpan)}`,
          withSource(node.expression),
          expression(node.trackBy),
        )
        visit(depth + 1, node.item)
        children(depth + 1, node.contextVariables)
        children(depth + 1, node.children)
        return children(depth, node.empty ? [node.empty] : [])
      case 'IfBlock':
        line(depth, type, block(node))
        return children(depth + 1, node.branches)
      case 'IfBlockBranch':
        line(depth, type, block(node), expression(node.expression))
        children(depth + 1, node.expressionAlias ? [node.expressionAlias] : [])
        return children(depth + 1, node.children)
      case 'UnknownBlock':
        return line(depth, type, text(node.name), `s=${span(node.sourceSpan)}`)
      default:
        throw new Error(`No text form of the node ${type}`)
    }
  }

  children(0, nodes ?? [])
  if (host != null) visit(0, host)
  return lines
}

/** Visits every node of a tree, outer nodes first. */
function* walk(node) {
  if (Array.isArray(node)) {
    for (const child of node) yield* walk(child)
    return
  }
  yield node
  const parts = {
    Element: ['attributes', 'inputs', 'outputs', 'directives', 'references', 'children'],
    Component: ['attributes', 'inputs', 'outputs', 'directives', 'references', 'children'],
    Directive: ['attributes', 'inputs', 'outputs', 'references'],
    Template: [
      'attributes',
      'inputs',
      'outputs',
      'directives',
      'templateAttrs',
      'references',
      'variables',
      'children',
    ],
    Content: ['attributes', 'children'],
    HostElement: ['bindings', 'listeners'],
    DeferredBlock: ['children', 'placeholder', 'loading', 'error'],
    DeferredBlockPlaceholder: ['children'],
    DeferredBlockLoading: ['children'],
    DeferredBlockError: ['children'],
    ContentBlock: ['variables', 'children'],
    BoundaryBlock: ['children', 'errorBlocks'],
    BoundaryErrorBlock: ['contextVariables', 'children'],
    SwitchBlock: ['groups'],
    SwitchBlockCaseGroup: ['children'],
    ForLoopBlock: ['item', 'contextVariables', 'children', 'empty'],
    ForLoopBlockEmpty: ['children'],
    IfBlock: ['branches'],
    IfBlockBranch: ['expressionAlias', 'children'],
  }[kind(node)]
  for (const part of parts ?? []) if (node[part] != null) yield* walk(node[part])
}

const OWNERS = new Set(['Element', 'Template', 'Component', 'Directive', 'HostElement'])
const SCOPED = new Set([
  'Template',
  'SwitchBlockCaseGroup',
  'IfBlockBranch',
  'ForLoopBlock',
  'ForLoopBlockEmpty',
  'DeferredBlock',
  'DeferredBlockError',
  'DeferredBlockLoading',
  'DeferredBlockPlaceholder',
  'Content',
  'ContentBlock',
  'BoundaryBlock',
  'BoundaryErrorBlock',
  'HostElement',
])

/**
 * Prints what a bound target answers, a line per answer that is not the default one.
 *
 * @param bound the `BoundTarget`
 * @param expressions the expression nodes the binder found something for
 * @param directiveName names a directive's metadata
 */
function boundTarget(bound, expressions, directiveName) {
  const lines = []
  const names = (directives) => list(directives.map(directiveName))
  const { template, host } = bound.target
  const entities = (node) => list([...bound.getEntitiesInScope(node)].map(nodeName))

  const nodes = [...(template ?? []), ...(host ? [host.node] : [])]
  const rootEntities = entities(null)
  if (rootEntities !== '[]') lines.push(`root scope ${rootEntities}`)
  for (const node of walk(nodes)) {
    const type = kind(node)
    const facts = []
    if (OWNERS.has(type)) {
      const directives = bound.getDirectivesOfNode(node)
      if (directives !== null) facts.push(`directives=${names(directives)}`)
      if (type === 'Element') {
        const foreign = bound.getForeignComponent(node)
        if (foreign !== null) facts.push(`foreign=${foreign.name}`)
      }
      if (
        type === 'Element' ||
        type === 'Component' ||
        type === 'Directive' ||
        type === 'Template'
      ) {
        const blocks = bound.getDeferBlocksOfNode(node)
        if (blocks.length > 0) facts.push(`deferBlocks=${list(blocks.map(nodeName))}`)
      }
      for (const conflict of bound.getConflictingHostDirectiveBindings(node) ?? []) {
        facts.push(
          `conflict=${conflict.kind}:${directiveName(conflict.directive)}.${conflict.classPropertyName}:${[...conflict.conflictingAliases].join('/')}`,
        )
      }
    }
    if (SCOPED.has(type)) {
      facts.push(`level=${bound.getNestingLevel(node)}`)
      const inScope = entities(node)
      if (inScope !== '[]') facts.push(`scope=${inScope}`)
    }
    if (type === 'BoundAttribute' || type === 'BoundEvent' || type === 'TextAttribute') {
      const consumer = bound.getConsumerOfBinding(node)
      if (consumer !== null) {
        facts.push(
          `consumer=${consumer.sourceSpan === undefined ? directiveName(consumer) : nodeName(consumer)}`,
        )
      }
    }
    if (type === 'Reference') {
      const target = bound.getReferenceTarget(node)
      if (target !== null) {
        facts.push(
          `target=${'directive' in target ? `${directiveName(target.directive)} on ${nodeName(target.node)}` : nodeName(target)}`,
        )
      }
    }
    if (type === 'Reference' || type === 'Variable' || type === 'LetDeclaration') {
      const definition = bound.getDefinitionNodeOfSymbol(node)
      if (definition !== null) facts.push(`definedBy=${nodeName(definition)}`)
    }
    if (type === 'DeferredBlock') {
      for (const [label, triggers] of [
        ['hydrate', node.hydrateTriggers],
        ['on', node.triggers],
        ['prefetch', node.prefetchTriggers],
      ]) {
        for (const name of ['hover', 'interaction', 'viewport']) {
          if (triggers[name] === undefined) continue
          facts.push(
            `${label}:${name}=${nodeName(bound.getDeferredTriggerTarget(node, triggers[name]))}`,
          )
        }
      }
    }
    if (facts.length > 0) lines.push(`${nodeName(node)} ${facts.join(' ')}`)
  }
  const answers = expressions.flatMap((ast) => {
    if (kind(ast) !== 'BindingPipe')
      return `${expressionName(ast)} target=${nodeName(bound.getExpressionTarget(ast))}`
    const blocks = bound.getDeferBlocksOfPipe(ast)
    return blocks.length > 0
      ? `${expressionName(ast)} deferBlocks=${list(blocks.map(nodeName))}`
      : []
  })
  lines.push(...answers.sort())
  const total = (label, value) => value !== '[]' && lines.push(`${label} ${value}`)
  total('used directives', names(bound.getUsedDirectives()))
  total('eagerly used directives', names(bound.getEagerlyUsedDirectives()))
  total('used pipes', list(bound.getUsedPipes()))
  total('eagerly used pipes', list(bound.getEagerlyUsedPipes()))
  total('defer blocks', list(bound.getDeferBlocks().map(nodeName)))
  return lines
}

module.exports = { boundTarget, expressionName, kind, nodeName, span, tree, walk }
