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
    private readonly file: ts.SourceFile,
    mappings: string,
  ) {
    this.mappings = decode(mappings)
  }

  /** Whether the node starts where Oxc's source map has a mapping: it maps only copied code. */
  has(node: ts.Node): boolean {
    const { line, character } = this.file.getLineAndCharacterOfPosition(node.getStart(this.file))
    return (this.mappings[line] ?? []).some((segment) => segment[0] === character)
  }
}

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
      isBlock ? comment.slice(2, -2) : comment.slice(2),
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
    // operand of a spread, and the factory needs help with `??`.
    if (
      ts.isParenthesizedExpression(node) &&
      !ts.isSpreadElement(node.parent) &&
      !ts.isSpreadAssignment(node.parent) &&
      !mixesNullishCoalescing(node)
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

/** Whether the node could be the `...(ngDevMode ? ... : ...)` that gives a signal its name. */
const isDebugName = (node: ts.Node): boolean =>
  ts.isSpreadElement(node) || ts.isSpreadAssignment(node)

/**
 * TypeScript gives a decorated class that refers to itself a second name for those references. It
 * decides that by what it parsed, which with ngtsc does not have the generated references yet. So
 * a class without other references is replaced by one that was never parsed.
 */
function detachGeneratedReferences(
  parsed: ts.ClassDeclaration,
  visited: ts.ClassDeclaration,
  copied: CopiedCode,
): ts.ClassDeclaration {
  const refersToItself = (node: ts.Node): boolean =>
    ts.isIdentifier(node)
      ? node !== parsed.name && node.text === parsed.name?.text
      : ts.forEachChild(node, refersToItself) === true
  if (parsed.members.some((member) => copied.has(member) && refersToItself(member))) return visited
  const { modifiers, name, typeParameters, heritageClauses, members } = visited
  return ts.setTextRange(
    factory.createClassDeclaration(modifiers, name, typeParameters, heritageClauses, members),
    visited,
  )
}

/** Rebuilds the generated code in a file Oxc compiled, and leaves the copied code alone. */
export function rebuildGeneratedCode(
  input: ts.SourceFile,
  copied: CopiedCode,
  keepPositions: boolean,
): ts.TransformerFactory<ts.SourceFile> {
  const specifiers = writtenSpecifiers(input)
  return (context) => (output) => {
    const onNode = keepPositions
      ? (rebuilt: ts.Node, node: ts.Node) =>
          void ts.setSourceMapRange(rebuilt, { pos: node.getStart(output), end: node.end })
      : undefined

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
      if (ts.isClassDeclaration(visited) && visited !== node && ts.getDecorators(visited)) {
        return detachGeneratedReferences(node as ts.ClassDeclaration, visited, copied)
      }
      return visited
    }
    return ts.visitEachChild(output, visit, context)
  }
}

/** Prints a whole file as if every node in it was generated. */
export function printGenerated(code: string, fileName: string): string {
  const file = ts.createSourceFile(fileName, code, ts.ScriptTarget.Latest, true)
  const { transformed } = ts.transform(file, [
    (context) => (sourceFile) =>
      factory.updateSourceFile(
        sourceFile,
        sourceFile.statements.map((statement) => withoutPositions(statement, sourceFile, context)),
      ),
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
