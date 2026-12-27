//! Questions to the type checker about nodes of a template.
//!
//! Ports `ngtsc/typecheck/src/template_symbol_builder.ts` (`SymbolBuilder`) and, of
//! `ngtsc/typecheck/src/checker.ts`, `getTypeOfSymbol`, `getTsSymbolOfSymbol` and
//! `getSourceMappingAtTcbLocation`, as far as `ngtsc/typecheck/extended` and
//! `ngtsc/typecheck/template_semantics` use them, and `ngtsc/typecheck/src/symbol_util.ts`.
//!
//! Upstream's checks ask while they walk the template, and each question searches the block from
//! its start. Here a check returns a [`Candidate`] with the question it depends on. All candidates
//! of a file are decided together, by the checker that has just checked the blocks: one walk over
//! a block finds the nodes for all its questions.

use oxc_angular_binder::changes::{Change, Changes};
use oxc_angular_binder::offsets::SourceRange;
use rustc_hash::FxHashMap;
use tsrs_ast::{Kind, Node, SourceFile, Symbol, SymbolFlags, is_function_declaration};
use tsrs_checker::{Checker, SignatureKind, Type, TypeFlags};
use tsrs_core::P;

use crate::check_file::TemplateFinding;
use crate::tcb_util::{
    get_source_location, get_type_check_id, parse_span_comment, read_span_comment,
};

/// The node of a template whose symbol is asked for (`getSymbolOfNode`).
///
/// An expression that reads a variable, a `@let` or a reference has the symbol of that: the binder
/// knows which it is, so a check never asks for it as an expression.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymbolQuery {
    /// An expression.
    Expression {
        /// Its span (`sourceSpan`).
        span: SourceRange,
        /// What is special about it.
        kind: ExpressionKind,
        /// Whether its place is that of what a cast or `!` is about, and not where that starts.
        looks_in_casts: bool,
    },
    /// A variable of the template, by its span.
    Variable(SourceRange),
    /// A `@let`, by its span.
    LetDeclaration(SourceRange),
    /// An element with a `*directive`. It has a symbol if there is a block. Its place is not known.
    Template,
}

/// How the node of an expression is found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExpressionKind {
    /// `a.b`. The span is that of the name then, as the block has it.
    PropertyRead,
    /// `a?.b`.
    SafePropertyRead {
        /// The span of the name (`nameSpan`).
        name_span: SourceRange,
        /// Whether it is found by the name alone, not with the reads after it.
        is_exact: bool,
        /// Whether the block has it as `a?.b`.
        is_native: bool,
    },
    /// Anything else.
    Other,
}

/// What has to be true for a [`Candidate`] to be a diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Question {
    /// The symbol exists.
    Exists,
    /// The symbol is a signal (`isSignalReference`).
    IsSignal,
    /// Whether the type of the whole expression is that of a signal, not that of the token where
    /// its symbol is.
    IsSignalExpression,
    /// The symbol exists and is not a signal.
    IsNotSignal,
    /// The type can be neither `null` nor `undefined`, and is not `any` or `unknown`.
    IsNeverNullish,
    /// The type can be called.
    IsCallable,
    /// The type can be called, and takes parameters or is a method.
    IsCallableWithParametersOrMethod,
}

/// A diagnostic, if the type checker agrees.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// What is reported.
    pub finding: TemplateFinding,
    /// What it depends on; `None` if it is certain.
    pub probe: Option<Box<Probe>>,
}

/// What a [`Candidate`] depends on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Probe {
    /// The symbol that the question is about.
    pub symbol: SymbolQuery,
    /// The question.
    pub question: Question,
    /// The symbol whose place in the block says where the diagnostic is. Without one, it is where
    /// the finding says.
    pub place: Option<SymbolQuery>,
    /// What is reported if the answer is no.
    pub otherwise: Option<Candidate>,
}

impl From<TemplateFinding> for Candidate {
    fn from(finding: TemplateFinding) -> Self {
        Self { finding, probe: None }
    }
}

/// `TcbLocation`s of a symbol, in bytes.
#[derive(Clone, Copy)]
struct SymbolLocation {
    /// `tcbLocation`, or `localVarLocation` of a variable.
    position: u32,
    /// `tcbTypeLocation` of an expression.
    type_range: Option<(u32, u32)>,
}

/// The nodes of a block by the span in the comment behind them, each in the order of the block.
struct Block {
    file: P<SourceFile>,
    nodes: FxHashMap<(u32, u32), Vec<P<Node>>>,
}

fn skip_parentheses(mut node: P<Node>) -> P<Node> {
    while node.kind() == Kind::ParenthesizedExpression
        && let Some(expression) = node.expression()
    {
        node = expression;
    }
    node
}

fn start_of(node: P<Node>, file: P<SourceFile>) -> u32 {
    tsrs_astnav::get_start_of_node(node, file, false)
}

/// `getTcbPositionForNode`.
fn tcb_position(node: P<Node>, file: P<SourceFile>, looks_in_casts: bool) -> u32 {
    let inner = match node.kind() {
        Kind::PropertyAccessExpression => {
            return node.name().map_or(0, |name| start_of(name, file));
        }
        Kind::ElementAccessExpression => {
            let argument = node.as_element_access_expression().argument_expression;
            return start_of(argument, file);
        }
        Kind::CallExpression => node.expression(),
        Kind::AsExpression | Kind::NonNullExpression if looks_in_casts => node.expression(),
        // `TypeReference` and `QualifiedName` are not nodes that a symbol is asked for.
        _ => None,
    };
    inner.map_or_else(|| start_of(node, file), |inner| tcb_position(inner, file, looks_in_casts))
}

impl Block {
    /// Walks over a block once. `spans` are those that are asked for.
    fn new(block: P<Node>, file: P<SourceFile>, spans: &[(u32, u32)]) -> Self {
        fn visit(
            node: P<Node>,
            file: P<SourceFile>,
            comments: &[u32],
            nodes: &mut FxHashMap<(u32, u32), Vec<P<Node>>>,
        ) {
            let start = node.pos().source_offset().unwrap_or(0);
            let next = comments.partition_point(|&comment| comment < start);
            let Some(&next) = comments.get(next) else { return };
            let nodes_of_span = read_span_comment(node, file)
                .and_then(|SourceRange { start, end }| nodes.get_mut(&(start, end)));
            if let Some(nodes) = nodes_of_span {
                nodes.push(node);
            } else if node.end().source_offset().is_some_and(|end| end <= next) {
                // Behind the last node in it are the same comments.
                return;
            }
            node.for_each_child(&mut |child| {
                visit(child, file, comments, nodes);
                false
            });
        }

        let mut nodes: FxHashMap<_, Vec<P<Node>>> =
            spans.iter().map(|&span| (span, Vec::new())).collect();
        // Most nodes are far from the comments with those spans.
        let start = block.pos().source_offset().unwrap_or(0) as usize;
        let end = block.end().source_offset().unwrap_or(0) as usize;
        let text = file.text().get(start..end).unwrap_or_default();
        let mut comments = Vec::new();
        for (index, _) in text.match_indices("/*") {
            let comment = &text[index + 2..];
            // Two numbers of 32 bits and a comma.
            let Some(end) = comment.bytes().take(22).position(|byte| byte == b'*') else {
                continue;
            };
            if parse_span_comment(&comment[..end])
                .is_some_and(|span| nodes.contains_key(&(span.start, span.end)))
            {
                comments.extend(u32::try_from(start + index));
            }
        }
        block.for_each_child(&mut |child| {
            visit(child, file, &comments, &mut nodes);
            false
        });
        Self { file, nodes }
    }

    /// `findFirstMatchingNode`.
    fn first(&self, span: SourceRange, filter: impl Fn(P<Node>) -> bool) -> Option<P<Node>> {
        self.nodes.get(&(span.start, span.end))?.iter().copied().find(|&node| filter(node))
    }

    /// `getSymbol`.
    fn symbol(&self, query: SymbolQuery) -> Option<SymbolLocation> {
        match query {
            SymbolQuery::Expression { span, kind, looks_in_casts } => {
                self.expression(span, kind, looks_in_casts)
            }
            SymbolQuery::Variable(span) => {
                let node = self.first(span, |node| node.kind() == Kind::VariableDeclaration)?;
                let is_for_of = node
                    .parent()
                    .and_then(|list| list.parent())
                    .is_some_and(|parent| parent.kind() == Kind::ForOfStatement);
                (is_for_of || node.initializer().is_some()).then(|| self.local_variable(node))?
            }
            SymbolQuery::LetDeclaration(span) => {
                let node = self.first(span, |node| node.kind() == Kind::VariableDeclaration)?;
                node.initializer().is_some().then(|| self.local_variable(node))?
            }
            SymbolQuery::Template => Some(SymbolLocation { position: 0, type_range: None }),
        }
    }

    /// `localVarLocation`.
    fn local_variable(&self, declaration: P<Node>) -> Option<SymbolLocation> {
        let position = start_of(declaration.name()?, self.file);
        Some(SymbolLocation { position, type_range: None })
    }

    /// `getSymbolOfTemplateExpression`.
    fn expression(
        &self,
        span: SourceRange,
        kind: ExpressionKind,
        looks_in_casts: bool,
    ) -> Option<SymbolLocation> {
        let mut node = None;
        // Property reads in templates usually map to a `PropertyAccessExpression`
        // (e.g. `ctx.foo`) so try looking for one first.
        if !matches!(
            kind,
            ExpressionKind::Other | ExpressionKind::SafePropertyRead { is_native: false, .. }
        ) {
            node = self.first(span, |node| node.kind() == Kind::PropertyAccessExpression);
        }
        // Otherwise fall back to searching for any AST node.
        if node.is_none() {
            node = self.first(span, |_| true);
        }
        // Safe property reads can be emitted as optional chaining in the TCB.
        // In that form, the full source span does not always map to a single node,
        // so fall back to resolving from the property name span.
        if node.is_none()
            && let ExpressionKind::SafePropertyRead { name_span, is_exact, is_native: true } = kind
        {
            node = self.first(name_span, |_| true).map(|name| {
                let mut node = name;
                while let Some(parent) = node.parent()
                    && match parent.kind() {
                        Kind::ParenthesizedExpression | Kind::NonNullExpression => true,
                        Kind::PropertyAccessExpression => !is_exact || parent.name() == Some(node),
                        Kind::ElementAccessExpression => !is_exact,
                        _ => false,
                    }
                {
                    node = parent;
                }
                node
            });
        }
        let node = skip_parentheses(node?);

        // If we have safe property read ("a?.b") in the legacy conditional form, we want to get the
        // Symbol for b, the `whenTrue` expression.
        let target = match kind {
            ExpressionKind::SafePropertyRead { .. }
                if node.kind() == Kind::ConditionalExpression =>
            {
                skip_parentheses(node.as_conditional_expression().when_true)
            }
            _ => node,
        };
        Some(SymbolLocation {
            position: tcb_position(target, self.file, looks_in_casts),
            type_range: Some((start_of(node, self.file), node.end().source_offset()?)),
        })
    }

    /// The node that `getTypeOfSymbol` asks the type of.
    fn type_node(&self, symbol: SymbolLocation) -> P<Node> {
        let Some((start, end)) = symbol.type_range else {
            return tsrs_astnav::get_token_at_position(self.file, symbol.position);
        };
        let token = tsrs_astnav::get_token_at_position(self.file, start);
        std::iter::successors(Some(token), |node| node.parent())
            .take_while(|node| node.end().source_offset().is_some_and(|at| at <= end))
            .filter(|&node| start_of(node, self.file) >= start)
            .last()
            .unwrap_or(token)
    }

    /// `getTsSymbolOfSymbol`, for the symbol of an expression.
    fn ts_symbol(&self, checker: &mut Checker, symbol: SymbolLocation) -> Option<P<Symbol>> {
        let node = tsrs_astnav::get_token_at_position(self.file, symbol.position);
        let found = checker.get_symbol_at_location_exported(node);
        let is_synthetic = match found {
            // For synthetic variables like `_t1`, we do not want to return the synthetic
            // declaration symbol itself. Instead, we fall back to its alias/type symbol.
            Some(symbol) => symbol.name().starts_with("_t"),
            None => node.kind() == Kind::Identifier && node.text().starts_with("_t"),
        };
        let found = if is_synthetic {
            let ty = checker.get_type_at_location(node);
            ty.alias().and_then(|alias| alias.symbol()).or_else(|| ty.symbol())
        } else {
            found
        };
        found.or_else(|| checker.get_type_at_location(node).symbol())
    }

    fn answer(&self, checker: &mut Checker, query: SymbolQuery, question: Question) -> bool {
        let Some(symbol) = self.symbol(query) else { return false };
        match question {
            Question::Exists => true,
            Question::IsSignal => {
                let node = tsrs_astnav::get_token_at_position(self.file, symbol.position);
                is_signal_type(checker.get_type_at_location(node))
            }
            Question::IsSignalExpression => {
                is_signal_type(checker.get_type_at_location(self.type_node(symbol)))
            }
            Question::IsNotSignal => !self.answer(checker, query, Question::IsSignal),
            Question::IsNeverNullish => {
                let ty = checker.get_type_at_location(self.type_node(symbol));
                // We should not make assumptions about the any and unknown types; using a nullish
                // coalescing operator is acceptable for those.
                !ty.flags().intersects(TypeFlags::Any | TypeFlags::Unknown)
                    // If the left operand's type is different from its non-nullable self, then it
                    // must contain a null or undefined.
                    && checker.get_non_nullable_type(ty) == ty
            }
            Question::IsCallable => {
                let ty = checker.get_type_at_location(self.type_node(symbol));
                !checker.get_signatures_of_type_exported(ty, SignatureKind::Call).is_empty()
            }
            Question::IsCallableWithParametersOrMethod => {
                let ty = checker.get_type_at_location(self.type_node(symbol));
                let signatures = checker.get_signatures_of_type_exported(ty, SignatureKind::Call);
                !signatures.is_empty()
                    && (signatures.iter().any(|signature| !signature.parameters().is_empty())
                        || self.ts_symbol(checker, symbol).is_some_and(|symbol| {
                            symbol.flags().intersects(SymbolFlags::Method)
                                || symbol.declarations().iter().any(|&node| is_method(node))
                        })
                        || signatures
                            .iter()
                            .any(|signature| signature.declaration().is_some_and(is_method)))
            }
        }
    }

    /// Decides on a candidate.
    fn decide(&self, checker: &mut Checker, candidate: &Candidate) -> Option<TemplateFinding> {
        let Candidate { finding, probe } = candidate;
        let Some(probe) = probe else { return Some(finding.clone()) };
        if !self.answer(checker, probe.symbol, probe.question) {
            return self.decide(checker, probe.otherwise.as_ref()?);
        }
        let mut finding = finding.clone();
        if let Some(place) = probe.place {
            // `getSourceMappingAtTcbLocation`.
            let position = self.symbol(place)?.position;
            finding.span = get_source_location(self.file, position, false)?.span;
        }
        Some(finding)
    }
}

fn is_method(node: P<Node>) -> bool {
    matches!(node.kind(), Kind::MethodDeclaration | Kind::MethodSignature)
}

/// Names of known signal functions.
const SIGNAL_FNS: [&str; 5] =
    ["WritableSignal", "Signal", "InputSignal", "InputSignalWithTransform", "ModelSignal"];

/// `isSignalReference`.
fn is_signal_type(ty: P<Type>) -> bool {
    [ty.symbol(), ty.alias().and_then(|alias| alias.symbol())]
        .into_iter()
        .flatten()
        .any(is_signal_symbol)
}

/// `isSignalSymbol`: whether a symbol points to a signal.
fn is_signal_symbol(symbol: P<Symbol>) -> bool {
    symbol.declarations().iter().any(|&declaration| {
        matches!(declaration.kind(), Kind::InterfaceDeclaration | Kind::TypeAliasDeclaration)
            && declaration.name().is_some_and(|name| SIGNAL_FNS.contains(&name.text()))
            && tsrs_ast::get_source_file_of_node(declaration).is_some_and(|file| {
                let name = file.file_name();
                ["@angular/core", "angular2/rc/packages/core", "bin/packages/core"]
                    .iter()
                    .any(|part| name.contains(part))
            })
    })
}

/// `findTypeCheckBlock`, for all blocks of a file.
fn find_type_check_blocks<'i>(
    file: P<SourceFile>,
    ids: impl Iterator<Item = &'i str>,
    changes: Changes,
) -> FxHashMap<&'i str, P<Node>> {
    fn visit(
        node: P<Node>,
        file: P<SourceFile>,
        blocks: &mut FxHashMap<&str, Option<P<Node>>>,
        is_nested: bool,
    ) {
        if is_function_declaration(node)
            && let Some(id) = get_type_check_id(node, file, false)
            && let Some(block) = blocks.get_mut(id)
        {
            block.get_or_insert(node);
        } else if is_nested {
            node.for_each_child(&mut |child| {
                visit(child, file, blocks, true);
                false
            });
        }
    }
    let mut blocks: FxHashMap<&str, Option<P<Node>>> = ids.map(|id| (id, None)).collect();
    // This is usually sufficient to find the TCB we're looking for.
    for &statement in file.statements().nodes() {
        visit(statement, file, &mut blocks, false);
    }
    // In case the TCB we're looking for is nested (which is not common).
    if changes.has(Change::NestedBlocks) && blocks.values().any(Option::is_none) {
        visit(file.as_node(), file, &mut blocks, true);
    }
    blocks.into_iter().filter_map(|(id, block)| Some((id, block?))).collect()
}

impl Candidate {
    /// Whether the type checker has to be asked.
    pub fn is_open(&self) -> bool {
        self.probe.is_some()
    }

    fn add_spans(&self, spans: &mut Vec<(u32, u32)>) {
        let Some(probe) = &self.probe else { return };
        for query in std::iter::once(probe.symbol).chain(probe.place) {
            let (span, name_span) = match query {
                SymbolQuery::Expression {
                    span,
                    kind: ExpressionKind::SafePropertyRead { name_span, .. },
                    ..
                } => (span, Some(name_span)),
                SymbolQuery::Expression { span, .. }
                | SymbolQuery::Variable(span)
                | SymbolQuery::LetDeclaration(span) => (span, None),
                SymbolQuery::Template => continue,
            };
            spans.extend(
                [Some(span), name_span].iter().flatten().map(|span| (span.start, span.end)),
            );
        }
        if let Some(otherwise) = &probe.otherwise {
            otherwise.add_spans(spans);
        }
    }
}

/// Decides on the candidates of a source file, in their order. `files` are the files that can have
/// the blocks: the type-check file, and the source file if there are blocks in it.
pub(crate) fn decide(
    checker: &mut Checker,
    files: &[P<SourceFile>],
    candidates: &[Candidate],
    changes: Changes,
) -> Vec<TemplateFinding> {
    // The candidates of a class are next to each other, so its questions are collected at once.
    let mut spans: FxHashMap<&str, Vec<(u32, u32)>> = FxHashMap::default();
    for candidate in candidates.iter().filter(|candidate| candidate.is_open()) {
        candidate.add_spans(spans.entry(&candidate.finding.id).or_default());
    }
    let mut blocks: FxHashMap<&str, Block> = FxHashMap::default();
    for &file in files {
        let missing = spans.keys().copied().filter(|id| !blocks.contains_key(id));
        let found = find_type_check_blocks(file, missing, changes);
        blocks
            .extend(found.into_iter().map(|(id, block)| (id, Block::new(block, file, &spans[id]))));
        if blocks.len() == spans.len() {
            break;
        }
    }
    candidates
        .iter()
        .filter_map(|candidate| match &candidate.probe {
            None => Some(candidate.finding.clone()),
            Some(_) => blocks.get(candidate.finding.id.as_str())?.decide(checker, candidate),
        })
        .collect()
}
