//! The diagnostics of templates.
//!
//! Ports of `ngtsc/typecheck/src/checker.ts` (`TemplateTypeCheckerImpl`) what yields diagnostics,
//! and `ngtsc/typecheck/src/diagnostics.ts`.

use oxc_angular_binder::changes::{Change, Changes};
use rustc_hash::FxHashMap;
use tsrs_ast::{Diagnostic as TsDiagnostic, Kind, Node, SourceFile};
use tsrs_checker::Checker;
use tsrs_core::P;

use crate::check_file::{CheckFile, ClassesById, TemplateFinding};
use crate::diagnostic::{Diagnostic, message_of, related_of};
use crate::expose_symbol::expose_symbol_suggestion;
use crate::kept::Found;
use crate::probe::decide;
use crate::session::{ProgramChanges, Session, UpdateStats};
use crate::tcb_util::get_source_location;
use crate::template_diagnostic::{
    finding_diagnostic, get_template_diagnostics, make_template_diagnostic,
};

/// `isAccessOnThis`: whether what starts at a byte position is a member of `this`.
pub(crate) fn is_access_on_this(text: &str, start: u32) -> bool {
    text.get(..start as usize)
        .is_some_and(|before| before.ends_with("this.") || before.ends_with("(this)."))
}

/// `shouldReportDiagnostic`: whether an error can come from the template, and not from the way
/// type-check code is written.
fn should_report_diagnostic(diagnostic: &TsDiagnostic, changes: Changes) -> bool {
    match diagnostic.code() {
        6133 // $var is declared but its value is never read.
        | 6199 // All variables are unused.
        | 2695 // Left side of comma operator is unused and has no side effects.
        | 7006 // Parameter '$event' implicitly has an 'any' type.
        => false,
        // Property 'X' is private and only accessible within class.
        // Here we're discarding private property reads error to allow them to be used in template
        // expressions.
        2341 if changes.has(Change::PrivateMembersInTemplates) => !diagnostic
            .file()
            .zip(diagnostic.pos())
            .is_some_and(|(file, start)| is_access_on_this(file.text(), start)),
        _ => true,
    }
}

/// `convertDiagnostic` and `translateDiagnostic`: a diagnostic in type-check code as one in the
/// template or the host bindings that the code is for.
fn convert_diagnostic(
    diagnostic: &TsDiagnostic,
    session: &Session,
    checker: &mut Checker,
    file: &CheckFile,
    classes: &ClassesById<'_>,
) -> Option<Diagnostic> {
    if !should_report_diagnostic(diagnostic, session.changes()) {
        return None;
    }
    let location = get_source_location(
        diagnostic.file()?,
        diagnostic.pos()?,
        /* is_diagnostics_request */ true,
    )?;
    let class = classes.get(location.id).filter(|class| !class.is_silent)?;
    let mapping = if location.in_host_bindings {
        class.has_host_bindings.then_some(&crate::check_file::TemplateMapping::Direct)?
    } else {
        class.template.as_ref()?
    };
    let deprecated =
        if diagnostic.reports_deprecated() { related_of(diagnostic, session) } else { Vec::new() };
    let mut message = message_of(diagnostic);
    if session.changes().has(Change::SymbolsToExpose)
        && let Some(component_file) = session.file(&file.source.name)
        && let Some(suggestion) = expose_symbol_suggestion(diagnostic, component_file, checker)
    {
        message.text.push(' ');
        message.text.push_str(&suggestion);
    }
    Some(make_template_diagnostic(
        &file.source,
        class,
        mapping,
        location.span,
        diagnostic.category().into(),
        diagnostic.code(),
        message,
        &[],
        deprecated,
    ))
}

/// `getGeneratedCodeRanges`: where the blocks of a type-check file are, in bytes.
///
/// We do a full AST traversal because TCBs can be generated inside closures (e.g. `it` blocks in
/// tests) so a shallow scan of top-level statements is insufficient.
fn generated_code_ranges(file: P<SourceFile>) -> Vec<(u32, u32)> {
    fn visit(node: P<Node>, ranges: &mut Vec<(u32, u32)>) {
        if node.kind() == Kind::InterfaceDeclaration {
            return;
        }
        if node.kind() == Kind::FunctionDeclaration
            && node.name().is_some_and(|name| name.text().starts_with("_tcb"))
            && let Some(end) = node.end().source_offset()
            && let Some(start) = node.pos().source_offset()
        {
            // TCBs never contain other TCBs or generated utilities, so we can skip traversing
            // inside them. Only the id is between `pos` and the start: nothing is reported there.
            ranges.push((start, end));
            return;
        }
        node.for_each_child(&mut |child| {
            visit(child, ranges);
            false
        });
    }
    let mut ranges = Vec::new();
    visit(file.as_node(), &mut ranges);
    ranges
}

/// `filterShimDiagnostics` for one diagnostic.
fn is_in_ranges(diagnostic: &TsDiagnostic, ranges: &[(u32, u32)]) -> bool {
    let Some(start) = diagnostic.pos() else { return true };
    // The ranges are in the order of the file and do not overlap.
    let after = ranges.partition_point(|&(from, _)| from <= start);
    after > 0 && start < ranges[after - 1].1
}

impl Session {
    /// Adds type-check files to the program, or replaces them.
    pub fn set_check_files(&mut self, files: &[CheckFile]) -> UpdateStats {
        let check_files: Vec<(&str, &str)> =
            files.iter().map(|file| (file.path.as_str(), file.text.as_str())).collect();
        let changed: Vec<&str> = files
            .iter()
            .filter(|file| {
                file.inline_source
                    .as_ref()
                    .is_some_and(|text| self.overlay().set(&file.source.name, text.as_str()))
            })
            .map(|file| file.source.name.as_str())
            .collect();
        // What else is in them than their text is not compared.
        self.forget_check_files(files.iter().map(|file| file.path.as_str()));
        self.update(ProgramChanges {
            changed: &changed,
            check_files: &check_files,
            ..ProgramChanges::default()
        })
    }

    /// `getDiagnosticsForFile`, and what the checks of templates found: everything about the
    /// templates and host bindings of the classes in each source file.
    ///
    /// The files have to be in the program: see [`set_check_files`](Self::set_check_files). Each
    /// type checker answers all questions about a file right after it has checked it.
    pub fn template_diagnostics(&self, files: &[CheckFile]) -> Vec<TemplateDiagnostics> {
        self.find_template_diagnostics(&files.iter().collect::<Vec<_>>())
    }

    /// The same, but what is known since an earlier program is not asked again. The files have to be
    /// those that the session was given last: that something else than the text of one is different
    /// is only noticed when it is given to the session.
    pub(crate) fn known_template_diagnostics(
        &self,
        files: &[CheckFile],
    ) -> Vec<TemplateDiagnostics> {
        let unknown: Vec<&CheckFile> = {
            let kept = self.kept();
            // A block in the source has the source checked too, which other files see.
            let is_known = |file: &&CheckFile| {
                file.inline_source.is_none() && kept.templates.contains_key(&self.path(&file.path))
            };
            files.iter().filter(|file| !is_known(file)).collect()
        };
        let mut found = self.find_template_diagnostics(&unknown).into_iter();
        let mut unknown = unknown.into_iter().peekable();
        let mut kept = self.kept();
        let all = files.iter().map(|file| {
            let path = self.path(&file.path);
            let is_unknown = |other: &&CheckFile| std::ptr::eq(*other, file);
            let Some(found) = unknown.next_if(is_unknown).and_then(|_| found.next()) else {
                let known = kept.templates.get(&path);
                return known.map_or_default(|(_, found)| found.result.clone());
            };
            let node = self.file(&file.path);
            if file.inline_source.is_none()
                && node.is_some_and(|node| !kept.is_never_kept(self.program, node))
            {
                let source = self.path(&file.source.name);
                let found = Found::new(Some(&path), found.clone(), |name| self.path(name));
                kept.templates.insert(path, (source, found));
            }
            found
        });
        all.collect()
    }

    /// Whether TypeScript reports nothing about the types in the type-check file of a source. For
    /// ngtsc, that of a JavaScript file is JavaScript too: it has the same path.
    fn is_unchecked_script(&self, source: &str) -> bool {
        let is_script = [".js", ".jsx", ".mjs", ".cjs"].iter().any(|it| source.ends_with(it));
        is_script && !self.options().check_js.is_true()
    }

    fn find_template_diagnostics(&self, files: &[&CheckFile]) -> Vec<TemplateDiagnostics> {
        // What to ask: for each file, the source if it has blocks, and the type-check file.
        // The type-check file comes last, so the questions wait for it.
        let mut asked = Vec::new();
        for (index, file) in files.iter().enumerate() {
            let source = file.inline_source.is_some().then_some((file.source.name.as_str(), false));
            for (name, is_check_file) in source.into_iter().chain([(file.path.as_str(), true)]) {
                asked.extend(self.file(name).map(|node| (index, node, is_check_file)));
            }
        }
        let nodes: Vec<P<SourceFile>> = asked.iter().map(|&(_, node, _)| node).collect();
        let owners: FxHashMap<usize, (usize, bool)> = asked
            .iter()
            .map(|&(index, node, is_check_file)| (node.addr(), (index, is_check_file)))
            .collect();

        let found = self.check(&nodes, |context, checker, node| {
            let Some(&(index, is_check_file)) = owners.get(&node.addr()) else {
                return FoundInFile::default();
            };
            let file = files[index];
            let mut diagnostics = if self.is_unchecked_script(&file.source.name) {
                Vec::new()
            } else {
                self.semantic_diagnostics_of(context, checker, node)
            };
            if is_check_file && file.copied_source && !diagnostics.is_empty() {
                let ranges = generated_code_ranges(node);
                diagnostics.retain(|diagnostic| is_in_ranges(diagnostic, &ranges));
            }
            let mut found = FoundInFile::default();
            if !diagnostics.is_empty() {
                let classes = ClassesById::new(&file.classes);
                found.diagnostics.extend(
                    diagnostics
                        .iter()
                        .filter_map(|it| convert_diagnostic(it, self, checker, file, &classes)),
                );
            }
            if is_check_file {
                let source = file.inline_source.as_ref().and_then(|_| self.file(&file.source.name));
                let nodes: Vec<P<SourceFile>> = std::iter::once(node).chain(source).collect();
                let changes = self.changes();
                found.semantics = decide(checker, &nodes, &file.semantics, changes);
                found.extended = decide(checker, &nodes, &file.extended, changes);
            }
            found
        });

        let mut results: Vec<TemplateDiagnostics> =
            files.iter().map(|_| TemplateDiagnostics::default()).collect();
        for ((index, ..), found) in asked.into_iter().zip(found) {
            let (file, result) = (files[index], &mut results[index]);
            result.type_checks.extend(found.diagnostics);
            let classes = ClassesById::new(&file.classes);
            let report = |findings: Vec<TemplateFinding>| {
                let diagnostic = |finding| finding_diagnostic(file, &classes, finding);
                findings.iter().filter_map(diagnostic).collect::<Vec<_>>()
            };
            result.semantics.extend(report(found.semantics));
            result.extended.extend(report(found.extended));
        }
        for (file, result) in files.iter().zip(&mut results) {
            if !file.genesis.is_empty() {
                let classes = ClassesById::new(&file.classes);
                let diagnostic = |finding| finding_diagnostic(file, &classes, finding);
                result.type_checks.extend(file.genesis.iter().filter_map(diagnostic));
            }
            for class in &file.classes {
                result.type_checks.extend(get_template_diagnostics(file, class));
            }
        }
        results
    }
}

/// What is wrong in the templates of a source file.
#[derive(Clone, Debug, Default)]
pub struct TemplateDiagnostics {
    /// What TypeScript says about the blocks, what their generation found, and the errors of the
    /// template's parser (`getDiagnosticsForFile`).
    pub type_checks: Vec<Diagnostic>,
    /// The diagnostics of [`crate::template_semantics`].
    pub semantics: Vec<Diagnostic>,
    /// The diagnostics of [`crate::extended`].
    pub extended: Vec<Diagnostic>,
}

/// What a type checker says about a file.
#[derive(Default)]
struct FoundInFile {
    diagnostics: Vec<Diagnostic>,
    semantics: Vec<TemplateFinding>,
    extended: Vec<TemplateFinding>,
}
