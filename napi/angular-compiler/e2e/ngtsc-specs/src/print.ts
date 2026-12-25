/**
 * Prints Oxc's output the way ngtsc would, by working on the syntax tree.
 *
 * ngtsc builds its generated code as TypeScript nodes without positions and leaves the formatting
 * to TypeScript's printer, and upstream's specs look for that text (`toContain('...')`). Oxc has
 * its own printer. So the generated parts of Oxc's output are rebuilt as nodes without positions,
 * which TypeScript then prints with the same spacing, quotes, line breaks and (only the needed)
 * parentheses. Names, order, imports, comments and structure stay exactly as Oxc emitted them.
 */
import { decode, type SourceMapMappings } from '@jridgewell/sourcemap-codec'
import ts from 'typescript'

import { GENERATED } from './compose_source_maps.ts'

const { factory, SyntaxKind } = ts

/** With the parameters TypeScript keeps to itself: visitors for lists and for tokens. */
const visitEachChild = ts.visitEachChild as (
  node: ts.Node,
  visitor: ts.Visitor,
  context: ts.TransformationContext,
  nodesVisitor: <N extends ts.Node>(
    nodes: ts.NodeArray<N> | undefined,
    visitor: ts.Visitor,
  ) => ts.NodeArray<N> | undefined,
  tokenVisitor: ts.Visitor,
) => ts.Node

/** Tells which nodes of Oxc's output were copied from the input. */
export class CopiedCode {
  private readonly mappings: SourceMapMappings

  constructor(
    private readonly input: ts.SourceFile,
    private readonly output: ts.SourceFile,
    mappings: string,
  ) {
    this.mappings = decode(mappings)
  }

  /** Whether Oxc's source map leads from the start of the node to the same text in the input. */
  has(node: ts.Node): boolean {
    const { input, output } = this
    const start = node.getStart(output)
    const { line, character } = output.getLineAndCharacterOfPosition(start)
    // Up to the end of its first word.
    const [text] = /^\w*\W?/.exec(output.text.slice(start, node.end))!
    return (this.mappings[line] ?? []).some(
      (segment) =>
        segment[0] === character &&
        segment[1] === 0 &&
        input.text.startsWith(text, input.getPositionOfLineAndCharacter(segment[2]!, segment[3]!)),
    )
  }
}

/** ngtsc writes the tags of a JSDoc comment on lines of their own. */
export const breakJsDocTags = (comment: string): string =>
  comment.includes('\n') || !/^\*\s*@/.test(comment)
    ? comment
    : `*\n${comment
        .slice(1)
        .trimEnd()
        .replace(/ (?=@(desc|meaning|suppress)\b)/g, '\n * ')}\n `.replace('*\n\n', '*\n')

const COMMENT = /\/\*[\s\S]*?\*\/|\/\/[^\n]*/g

/** Copies the comments in front of `node` in `text` to `to`, which has no positions. */
function copyComments(text: string, node: ts.Node, sourceFile: ts.SourceFile, to: ts.Node): void {
  const trivia = text.slice(node.pos, node.getStart(sourceFile))
  for (const match of trivia.matchAll(COMMENT)) {
    const comment = match[0]
    const isBlock = comment.startsWith('/*')
    ts.addSyntheticLeadingComment(
      to,
      isBlock ? SyntaxKind.MultiLineCommentTrivia : SyntaxKind.SingleLineCommentTrivia,
      isBlock ? breakJsDocTags(comment.slice(2, -2)) : comment.slice(2),
      // Where ngtsc breaks the line after a comment.
      !isBlock || comment.startsWith('/**') || comment === '/* @ts-ignore */',
    )
  }
}

function binaryOperator(node: ts.Node): ts.SyntaxKind | undefined {
  while (ts.isParenthesizedExpression(node)) node = node.expression
  return ts.isBinaryExpression(node) ? node.operatorToken.kind : undefined
}

/** `a ?? (b || c)` needs its parentheses, but TypeScript's factory does not add them. */
function mixesNullishCoalescing(node: ts.ParenthesizedExpression): boolean {
  const outer = binaryOperator(node.parent)
  const inner = binaryOperator(node)
  const isLogical = (kind?: ts.SyntaxKind) =>
    kind === SyntaxKind.BarBarToken || kind === SyntaxKind.AmpersandAmpersandToken
  return (
    (outer === SyntaxKind.QuestionQuestionToken && isLogical(inner)) ||
    (isLogical(outer) && inner === SyntaxKind.QuestionQuestionToken)
  )
}

/** `(-a) ** b` needs its parentheses too, and gets none from the factory either. */
function isUnaryBase(node: ts.ParenthesizedExpression): boolean {
  const { expression, parent } = node
  return (
    ts.isBinaryExpression(parent) &&
    parent.operatorToken.kind === SyntaxKind.AsteriskAsteriskToken &&
    parent.left === node &&
    (ts.isPrefixUnaryExpression(expression) ||
      ts.isTypeOfExpression(expression) ||
      ts.isVoidExpression(expression))
  )
}

/** Oxc writes none around a name itself, so these come from the input, as in ngtsc's output. */
function wrapsName(node: ts.ParenthesizedExpression): boolean {
  let { expression } = node
  while (ts.isParenthesizedExpression(expression)) expression = expression.expression
  return ts.isIdentifier(expression)
}

/**
 * Rebuilds generated code without positions.
 *
 * @param onNode Called with each rebuilt node and the one it was built from.
 */
export function withoutPositions<T extends ts.Node>(
  root: T,
  sourceFile: ts.SourceFile,
  context: ts.TransformationContext,
  onNode?: (rebuilt: ts.Node, node: ts.Node) => void,
): T {
  const text = sourceFile.text

  const rebuildNodes = <N extends ts.Node>(
    nodes: ts.NodeArray<N> | undefined,
    visitor: ts.Visitor,
  ) => nodes && factory.createNodeArray(nodes.map((node) => visitor(node) as unknown as N))

  /** `outerPos` is where the parent starts, whose comments are already copied. */
  const rebuild = (node: ts.Node, outerPos: number): ts.Node => {
    // ngtsc leaves parentheses to TypeScript's factory. It writes them itself around the
    // operand of a spread, and the factory needs help with `??` and `**`.
    if (
      ts.isParenthesizedExpression(node) &&
      !ts.isSpreadElement(node.parent) &&
      !ts.isSpreadAssignment(node.parent) &&
      !wrapsName(node) &&
      !mixesNullishCoalescing(node) &&
      !isUnaryBase(node)
    ) {
      const inner = rebuild(node.expression, node.expression.pos)
      if (node.pos !== outerPos) copyComments(text, node, sourceFile, inner)
      return inner
    }

    let rebuilt: ts.Node
    if (ts.isStringLiteral(node)) {
      rebuilt = factory.createStringLiteral(node.text)
    } else if (ts.isNumericLiteral(node)) {
      rebuilt = factory.createNumericLiteral(node.text)
    } else if (ts.isTemplateLiteralToken(node)) {
      const raw = node.getText(sourceFile).slice(1)
      if (ts.isNoSubstitutionTemplateLiteral(node)) {
        rebuilt = factory.createNoSubstitutionTemplateLiteral(node.text, raw.slice(0, -1))
      } else if (ts.isTemplateHead(node)) {
        rebuilt = factory.createTemplateHead(node.text, raw.slice(0, -2))
      } else if (ts.isTemplateMiddle(node)) {
        rebuilt = factory.createTemplateMiddle(node.text, raw.slice(0, -2))
      } else {
        rebuilt = factory.createTemplateTail(node.text, raw.slice(0, -1))
      }
    } else {
      const visitor = (child: ts.Node) => rebuild(child, node.pos)
      rebuilt = visitEachChild(node, visitor, context, rebuildNodes, visitor)
      if (rebuilt === node) {
        rebuilt = (factory as unknown as { cloneNode(node: ts.Node): ts.Node }).cloneNode(node)
      }
      // ngtsc never asks for more lines than the printer uses by itself.
      if (
        ts.isObjectLiteralExpression(rebuilt) ||
        ts.isArrayLiteralExpression(rebuilt) ||
        ts.isBlock(rebuilt)
      ) {
        ;(rebuilt as { multiLine?: boolean }).multiLine = undefined
      }
    }
    // ngtsc asks for these to be printed on one line.
    if (ts.isTupleTypeNode(rebuilt) || ts.isTypeLiteralNode(rebuilt)) {
      ts.setEmitFlags(rebuilt, ts.EmitFlags.SingleLine)
    }
    ts.setTextRange(rebuilt, { pos: -1, end: -1 })
    if (node.pos !== outerPos) copyComments(text, node, sourceFile, rebuilt)
    onNode?.(rebuilt, node)
    return rebuilt
  }

  return rebuild(root, -1) as T
}

/** The specifiers of the input's imports as written, quotes included, keyed by module name. */
function writtenSpecifiers(input: ts.SourceFile): Map<string, string> {
  const specifiers = new Map<string, string>()
  for (const statement of input.statements) {
    if (ts.isImportDeclaration(statement) && ts.isStringLiteral(statement.moduleSpecifier)) {
      specifiers.set(statement.moduleSpecifier.text, statement.moduleSpecifier.getText(input))
    }
  }
  return specifiers
}

/**
 * The names of parameters the input always writes in parentheses as in `(value) => value`. ngtsc
 * copies such a function from the input. Oxc prints it, always with parentheses.
 */
function parenthesizedParameters(input: ts.SourceFile): Set<string> {
  const withParentheses = new Set<string>()
  const without = new Set<string>()
  const visit = (node: ts.Node): void => {
    if (ts.isArrowFunction(node) && node.parameters.length === 1) {
      const names = node.parameters[0].pos === node.pos ? without : withParentheses
      names.add(node.parameters[0].name.getText(input))
    }
    ts.forEachChild(node, visit)
  }
  visit(input)
  return new Set([...withParentheses].filter((name) => !without.has(name)))
}

/** Whether the node could be the `...(ngDevMode ? ... : ...)` that gives a signal its name. */
const isDebugName = (node: ts.Node): boolean =>
  ts.isSpreadElement(node) || ts.isSpreadAssignment(node)

/** The names of the input's classes whose members refer to the class. */
function selfReferringClasses(input: ts.SourceFile): Set<string> {
  const names = new Set<string>()
  const visit = (node: ts.Node): void => {
    if (ts.isClassDeclaration(node) && node.name) {
      const { text } = node.name
      const refersToClass = (child: ts.Node): boolean =>
        ts.isIdentifier(child)
          ? child.text === text
          : ts.forEachChild(child, refersToClass) === true
      if (node.members.some(refersToClass)) names.add(text)
    }
    ts.forEachChild(node, visit)
  }
  visit(input)
  return names
}

/**
 * TypeScript gives a decorated class whose members refer to it a second name for that. It decides
 * so by what it parsed, which with ngtsc does not have the generated members yet. So a class that
 * does not refer to itself in the input is replaced by one that was never parsed.
 */
function detachGeneratedReferences(
  visited: ts.ClassDeclaration,
  output: ts.SourceFile,
  { emitDecoratorMetadata, target = ts.ScriptTarget.Latest }: ts.CompilerOptions,
): ts.ClassDeclaration {
  const { modifiers, name, typeParameters, heritageClauses, members } = visited
  const detached = ts.setTextRange(
    factory.createClassDeclaration(modifiers, name, typeParameters, heritageClauses, members),
    visited,
  )
  // Decorator metadata needs a parsed node, to look up the types of the parameters from. Static
  // members TypeScript has to move out of the class need the class itself.
  const nearby = output.statements.find(ts.isImportDeclaration)
  return emitDecoratorMetadata && target >= ts.ScriptTarget.ES2022 && nearby !== undefined
    ? ts.setOriginalNode(detached, nearby)
    : detached
}

/** Rebuilds the generated code in a file Oxc compiled, and leaves the copied code alone. */
export function rebuildGeneratedCode(
  input: ts.SourceFile,
  copied: CopiedCode,
  keepPositions: boolean,
): ts.TransformerFactory<ts.SourceFile> {
  const specifiers = writtenSpecifiers(input)
  const parenthesized = parenthesizedParameters(input)
  const selfReferring = selfReferringClasses(input)
  return (context) => (output) => {
    // Its positions are after the space in front of a node already.
    const generated = ts.createSourceMapSource(GENERATED, output.text, (pos) => pos)
    const onNode = (rebuilt: ts.Node, node: ts.Node): void => {
      // ngtsc maps no statements and members. The code after one can start where it ends.
      if (keepPositions && !ts.isStatement(node) && !ts.isClassElement(node)) {
        ts.setSourceMapRange(rebuilt, {
          pos: node.getStart(output),
          end: node.end,
          source: generated,
        })
      }
      if (
        ts.isParameter(rebuilt) &&
        ts.isIdentifier(rebuilt.name) &&
        parenthesized.has(rebuilt.name.text)
      ) {
        // The printer leaves the parentheses out if the parameter starts where the function does.
        ts.setTextRange(rebuilt, { pos: -2, end: -2 })
      }
    }

    const visit = (node: ts.Node): ts.Node => {
      if (ts.isImportDeclaration(node) && ts.isStringLiteral(node.moduleSpecifier)) {
        // An import ngtsc changes keeps its module specifier node, so its quotes; the ones it
        // adds are namespace imports.
        const written = specifiers.get(node.moduleSpecifier.text)
        const isAdded =
          node.importClause?.namedBindings !== undefined &&
          ts.isNamespaceImport(node.importClause.namedBindings) &&
          !copied.has(node.importClause.namedBindings)
        if (written === undefined || isAdded) return withoutPositions(node, output, context)
        if (node.moduleSpecifier.getText(output) === written) return node
        return factory.updateImportDeclaration(
          node,
          node.modifiers,
          node.importClause,
          factory.createStringLiteral(node.moduleSpecifier.text, written.startsWith("'")),
          node.attributes,
        )
      }
      if (
        (ts.isStatement(node) || ts.isClassElement(node) || isDebugName(node)) &&
        !copied.has(node)
      ) {
        return withoutPositions(node, output, context, onNode)
      }
      const visited = ts.visitEachChild(node, visit, context)
      // ngtsc makes a new list to add the debug name to, which drops a trailing comma.
      if (
        ts.isCallExpression(visited) &&
        visited.arguments !== (node as typeof visited).arguments
      ) {
        return factory.updateCallExpression(visited, visited.expression, visited.typeArguments, [
          ...visited.arguments,
        ])
      }
      if (
        ts.isObjectLiteralExpression(visited) &&
        visited !== node &&
        visited.properties[0]?.pos === -1
      ) {
        return factory.updateObjectLiteralExpression(visited, [...visited.properties])
      }
      if (ts.isClassDeclaration(visited) && visited !== node) {
        const refersToItself = visited.name === undefined || selfReferring.has(visited.name.text)
        return refersToItself
          ? visited
          : detachGeneratedReferences(visited, output, context.getCompilerOptions())
      }
      return visited
    }
    return ts.visitEachChild(output, visit, context)
  }
}

/** Prints a whole file as if every node in it was generated. */
export function printGenerated(
  code: string,
  fileName: string,
  transformers: ts.TransformerFactory<ts.SourceFile>[] = [],
): string {
  const file = ts.createSourceFile(fileName, code, ts.ScriptTarget.Latest, true)
  const { transformed } = ts.transform(file, [
    (context) => (sourceFile) =>
      factory.updateSourceFile(
        sourceFile,
        sourceFile.statements.map((statement) => withoutPositions(statement, sourceFile, context)),
      ),
    ...transformers,
  ])
  return ts.createPrinter({ newLine: ts.NewLineKind.LineFeed }).printFile(transformed[0])
}

const IVY_DECLARATION = /^(ɵ|ngAcceptInputType_)/

/** Prints the static members Oxc added to a `.d.ts` file like the rest of the file. */
export function printAddedDeclarations(code: string, fileName: string): string {
  const file = ts.createSourceFile(fileName, code, ts.ScriptTarget.Latest, true)
  const { transformed } = ts.transform(file, [
    (context) => (sourceFile) => {
      const visit = (node: ts.Node): ts.Node => {
        const isAdded =
          ts.isPropertyDeclaration(node) &&
          ts.isIdentifier(node.name) &&
          IVY_DECLARATION.test(node.name.text)
        return isAdded
          ? withoutPositions(node, sourceFile, context)
          : ts.visitEachChild(node, visit, context)
      }
      return ts.visitEachChild(sourceFile, visit, context)
    },
  ])
  return ts.createPrinter({ newLine: ts.NewLineKind.LineFeed }).printFile(transformed[0])
}
