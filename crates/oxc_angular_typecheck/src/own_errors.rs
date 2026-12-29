//! The errors that a type checker finds in a file.
//!
//! `getSemanticDiagnostics` of a program also has those that say why a file is in the program, such
//! as TS6059. tsrs explains all files at once as soon as one of them is asked for, and a part of that
//! is not freed with the program. After most edits the reasons are the ones that they were, so the
//! two are asked for apart. tsrs has no function for that, so this ports what it does.

use rustc_hash::FxHashMap;
use tsrs_ast::{CommentDirective, CommentDirectiveKind, Diagnostic, SourceFile, new_diagnostic};
use tsrs_checker::Checker;
use tsrs_compiler::{
    Program, filter_no_emit_semantic_diagnostics, sort_and_deduplicate_diagnostics,
};
use tsrs_core::{Context, P, ScriptKind};
use tsrs_diagnostics::UNUSED_TS_EXPECT_ERROR_DIRECTIVE;
use tsrs_scanner::{compute_line_of_position, get_ecma_line_starts};

use crate::namespace_imports::{self, Interop};

/// Whether [`own_errors`] has no others. JavaScript has more rules, which are left to tsrs.
pub fn are_apart(file: P<SourceFile>) -> bool {
    matches!(file.script_kind(), ScriptKind::TS | ScriptKind::TSX)
}

/// The errors of the binder and the checker in a file, sorted (`getBindAndCheckDiagnostics`). For
/// JavaScript, [all errors](are_apart).
pub fn own_errors(
    program: &'static Program,
    context: &Context,
    checker: &mut Checker,
    file: P<SourceFile>,
    interop: Interop,
) -> Vec<P<Diagnostic>> {
    if !are_apart(file) {
        let found = program.get_semantic_diagnostics_with_checker(context, checker, file);
        return sort_and_deduplicate_diagnostics(&found);
    }
    if program.skip_type_checking(file, /* ignore_no_check */ false) {
        return Vec::new();
    }
    let mut found = file.bind_diagnostics().to_vec();
    found.extend(checker.get_diagnostics_exported(context, file));
    found.extend(namespace_imports::errors(program, checker, file, interop));
    let found = without_expected(file, found);
    let found = filter_no_emit_semantic_diagnostics(found, &program.options());
    sort_and_deduplicate_diagnostics(&found)
}

/// Leaves out what a `@ts-ignore` or `@ts-expect-error` is for, and adds an error for each of the
/// latter that is for nothing (`getDiagnosticsWithPrecedingDirectives`).
fn without_expected(file: P<SourceFile>, mut found: Vec<P<Diagnostic>>) -> Vec<P<Diagnostic>> {
    let directives = file.comment_directives.get();
    if directives.is_empty() {
        return found;
    }
    let starts = get_ecma_line_starts(&*file);
    // The last one of a line counts.
    let mut by_line: FxHashMap<usize, CommentDirective> = directives
        .iter()
        .filter_map(|directive| {
            let start = directive.loc.pos().source_offset()?;
            Some((compute_line_of_position(starts, start), *directive))
        })
        .collect();
    found.retain(|diagnostic| {
        let Some(start) = diagnostic.pos().filter(|_| diagnostic.file() == Some(file)) else {
            return true;
        };
        for line in (0..compute_line_of_position(starts, start)).rev() {
            if let Some(directive) = by_line.get_mut(&line) {
                directive.kind = CommentDirectiveKind::Ignore;
                return false;
            }
            if !is_comment_or_blank(&file.text()[starts[line] as usize..]) {
                break;
            }
        }
        true
    });
    let unused = by_line.values().filter(|it| it.kind == CommentDirectiveKind::ExpectError);
    found.extend(
        unused.map(|it| new_diagnostic(Some(file), it.loc, &UNUSED_TS_EXPECT_ERROR_DIRECTIVE, &[])),
    );
    found
}

/// Whether the line at the start of `text` has no code.
fn is_comment_or_blank(text: &str) -> bool {
    let rest = text.trim_start_matches([' ', '\t']);
    rest.is_empty() || rest.starts_with(['\r', '\n']) || rest.starts_with("//")
}

#[cfg(test)]
mod tests {
    use super::own_errors;
    use crate::config::Config;
    use crate::namespace_imports::Interop;
    use crate::overlay::Overlay;
    use crate::session::Session;

    #[test]
    fn finds_what_tsrs_finds() {
        let texts = [
            ("none.ts", "const a: string = 1;\nconst b = 1, b = 2;\nexport {};\n"),
            ("expected.ts", "// @ts-expect-error\nconst a: string = 1;\nexport {};\n"),
            ("unused.ts", "// @ts-expect-error\nconst a = 1;\n// @ts-ignore\nexport {};\n"),
            (
                "lines.ts",
                "// @ts-ignore\r\n\r\n \t// b\r\n\tconst a: string = 1;\r\nexport {};\r\n",
            ),
            ("block.ts", "/* @ts-ignore */\n/* b */\nconst a: string = 1;\nexport {};\n"),
            ("one.ts", "/* @ts-expect-error */ const a: string = 1;\nexport {};\n"),
            ("two.ts", "/* @ts-ignore */ /* @ts-expect-error */\nexport const a = 1;\n"),
            ("many.ts", "// @ts-expect-error\nexport const a: string = 1, b: string = 2;\n"),
            ("bound.ts", "const a = 1;\n// @ts-ignore\nconst a = 2;\nexport {};\n"),
            ("unchecked.ts", "// @ts-nocheck\n// @ts-expect-error\nexport const a = 1;\n"),
            ("wide.ts", "'\u{1f600}\u{e9}';\n// @ts-ignore \u{e9}\nexport const a: string = 1;\n"),
            ("view.tsx", "export const a = <b>\n{/* @ts-expect-error */}\n<c d={1} />\n</b>;\n"),
            (
                "script.js",
                "/** @type {string} */\n// @ts-ignore\nexport const a = 1;\nlet b; let b;\n",
            ),
        ];
        let overlay = Overlay::in_memory();
        let names = texts.map(|(name, _)| format!("\"{name}\"")).join(", ");
        for (name, text) in texts {
            overlay.set(&format!("/{name}"), text);
        }
        let options = r#""strict": true, "allowJs": true, "checkJs": true, "jsx": "preserve""#;
        overlay.set(
            "/tsconfig.json",
            format!(r#"{{ "files": [{names}], "compilerOptions": {{ {options} }} }}"#),
        );
        let config = Config::read("/tsconfig.json", "/", None, &overlay);
        assert!(config.errors.is_empty(), "{:?}", config.errors);
        let session = Session::open(config, overlay, Some(1));
        let files: Vec<_> =
            texts.iter().map(|(name, _)| session.file(&format!("/{name}")).unwrap()).collect();
        let found = session.check(&files, |context, checker, file| {
            let program = session.program;
            let own = own_errors(program, context, checker, file, Interop::new(&program.options()));
            let all = program.get_semantic_diagnostics_with_checker(context, checker, file);
            let all = tsrs_compiler::sort_and_deduplicate_diagnostics(&all);
            [own, all].map(|found| {
                found.iter().map(|it| (it.code(), it.pos(), it.end())).collect::<Vec<_>>()
            })
        });
        let mut counts = Vec::new();
        for ((name, _), [own, all]) in texts.iter().zip(found) {
            assert_eq!(own, all, "{name}");
            counts.push(own.len());
        }
        assert_eq!(counts, [3, 0, 1, 0, 1, 2, 1, 0, 1, 0, 0, 2, 2]);
    }
}
