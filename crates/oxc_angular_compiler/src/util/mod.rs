//! Shared utilities for the Angular compiler.

pub mod chars;
mod deferred_time;
#[cfg(feature = "cross_file_elision")]
pub mod file_stamp;
pub(crate) mod legacy_animation;
mod line_index;
pub(crate) mod lone_surrogate;
mod parse_util;
pub(crate) mod print_program;
#[cfg(feature = "cross_file_elision")]
pub(crate) mod read_text;
mod type_extract;

pub use deferred_time::*;
pub use line_index::LineIndex;
pub use parse_util::*;
pub use type_extract::*;

/// How many bytes at the start of `text` are ASCII characters that end no line.
pub fn plain_run(text: &[u8]) -> usize {
    const ONES: u64 = u64::MAX / 0xFF;
    const HIGH_BITS: u64 = ONES * 0x80;
    // The high bit of the first byte that is 0 (and maybe of ones after it), in little endian order
    let first_zero = |word: u64| word.wrapping_sub(ONES) & !word & HIGH_BITS;
    // Lines are too short for vector code
    let (words, rest) = text.as_chunks::<8>();
    for (index, bytes) in words.iter().enumerate() {
        let word = u64::from_le_bytes(*bytes);
        let ends = word & HIGH_BITS
            | first_zero(word ^ (ONES * b'\n' as u64))
            | first_zero(word ^ (ONES * b'\r' as u64));
        if ends != 0 {
            return index * 8 + ends.trailing_zeros() as usize / 8;
        }
    }
    let is_plain = |byte: &&u8| byte.is_ascii() && !matches!(byte, b'\n' | b'\r');
    words.len() * 8 + rest.iter().take_while(is_plain).count()
}

/// Whether `ch`, followed by `next`, ends a line. Lines end where a JS engine ends
/// them (ECMAScript `LineTerminatorSequence`): at `\n`, `\r`, U+2028 and U+2029, with
/// `\r\n` ending one line, at its `\n`.
pub fn is_line_break(ch: char, next: Option<char>) -> bool {
    match ch {
        '\n' | '\u{2028}' | '\u{2029}' => true,
        '\r' => next != Some('\n'),
        _ => false,
    }
}

/// The 1-based line and column of a byte offset in `text`, as TypeScript's
/// `getLineAndCharacterOfPosition` (which `ngc` reports) and Babel count them: a
/// column counts UTF-16 code units, and a line ends at LF, CR, CRLF, U+2028 or U+2029.
pub fn line_and_column(text: &str, offset: u32) -> (usize, usize) {
    let (mut line, mut column) = (1, 1);
    for (start, ch) in text[..(offset as usize).min(text.len())].char_indices() {
        if is_line_break(ch, text[start + ch.len_utf8()..].chars().next()) {
            (line, column) = (line + 1, 1);
        } else {
            column += ch.len_utf16();
        }
    }
    (line, column)
}

/// [`line_and_column`] of a byte offset in the text of a whole file, which may start
/// with a BOM. TypeScript drops a leading U+FEFF when it reads a file, so it takes no
/// column. An offset is still a byte offset into `text`, BOM included.
pub fn file_line_and_column(text: &str, offset: u32) -> (usize, usize) {
    let mut end = (offset as usize).min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    // An offset inside the BOM (only 0 is a char boundary there) is at line 1, column 1.
    let skip = if text.starts_with('\u{FEFF}') { 3.min(end) } else { 0 };
    line_and_column(&text[skip..], u32::try_from(end - skip).unwrap_or(u32::MAX))
}

/// Whether `program` exports its top-level declarations even without `export`
/// (TypeScript's `ExportContext`): a declaration file that is a module does,
/// without `export {}`, `export ... from`, `export *`, `export =` or
/// `export default <expr>`.
#[cfg(feature = "cross_file_elision")]
pub(crate) fn exports_every_declaration(program: &oxc_ast::ast::Program<'_>) -> bool {
    use oxc_ast::ast::Statement;
    program.source_type.is_typescript_definition()
        && !program.source_type.is_script()
        && !program.body.iter().any(|stmt| match stmt {
            Statement::ExportNamedDeclaration(_)
            | Statement::ExportFromDeclaration(_)
            | Statement::ExportAllDeclaration(_)
            | Statement::TSExportAssignment(_) => true,
            Statement::ExportDefaultDeclaration(export) => export.declaration.is_expression(),
            _ => false,
        })
}

/// The class's constructor implementation: the one with a body. Overload
/// signatures (no body) are skipped, since the implementation is what runs and
/// what carries the parameter decorators.
///
/// See: packages/compiler-cli/src/ngtsc/reflection/src/typescript.ts
/// (`TypeScriptReflectionHost.getConstructorParameters`)
pub fn find_constructor<'c, 'a>(
    class: &'c oxc_ast::ast::Class<'a>,
) -> Option<&'c oxc_ast::ast::MethodDefinition<'a>> {
    class.body.body.iter().find_map(|element| match element {
        oxc_ast::ast::ClassElement::MethodDefinition(method)
            if method.kind.is_constructor() && method.value.body.is_some() =>
        {
            Some(&**method)
        }
        _ => None,
    })
}

/// A constructor parameter as ngtsc's `getConstructorParameters` sees it: a
/// plain parameter or the rest parameter, which oxc keeps apart in
/// `FormalParameters.rest`.
#[derive(Clone, Copy)]
pub struct CtorParam<'c, 'a> {
    /// The parameter's decorators.
    pub decorators: &'c oxc_allocator::Vec<'a, oxc_ast::ast::Decorator<'a>>,
    /// The parameter's type annotation.
    pub type_annotation: Option<&'c oxc_ast::ast::TSTypeAnnotation<'a>>,
    /// Whether this is the rest parameter (`...args`).
    #[cfg(feature = "cross_file_elision")]
    pub is_rest: bool,
    /// The parameter's name or pattern (`xs` for `...xs`).
    pub pattern: &'c oxc_ast::ast::BindingPattern<'a>,
}

/// Every parameter of `params` in order, the rest parameter last.
///
/// See: packages/compiler-cli/src/ngtsc/reflection/src/typescript.ts
/// (`TypeScriptReflectionHost.getConstructorParameters` maps all of
/// `node.parameters`, the rest one included)
pub fn ctor_params<'c, 'a>(
    params: &'c oxc_ast::ast::FormalParameters<'a>,
) -> impl Iterator<Item = CtorParam<'c, 'a>> {
    let items = params.items.iter().map(|param| CtorParam {
        decorators: &param.decorators,
        type_annotation: param.type_annotation.as_deref(),
        #[cfg(feature = "cross_file_elision")]
        is_rest: false,
        pattern: &param.pattern,
    });
    let rest = params.rest.iter().map(|rest| CtorParam {
        decorators: &rest.decorators,
        type_annotation: rest.type_annotation.as_deref(),
        #[cfg(feature = "cross_file_elision")]
        is_rest: true,
        pattern: &rest.rest.argument,
    });
    items.chain(rest)
}

/// A class declaration of a file, with the top-level statement it is in.
pub struct DeclaredClass<'p, 'a> {
    /// The declaration.
    pub class: &'p oxc_ast::ast::Class<'a>,
    /// The class's own declaration (`export` / `export default` included) for
    /// a top-level class; for a nested one, the top-level statement holding
    /// the function or block it is declared in.
    pub top_level: &'p oxc_ast::ast::Statement<'a>,
    /// Declared in a function body, block or `namespace` rather than at the
    /// top level. ngtsc compiles these too, and hoists their constants to the
    /// file top.
    pub nested: bool,
    /// For a class declared directly in a `namespace` body, that namespace's
    /// dotted name (`A.B`). ngtsc only adds statements next to a class in a
    /// block or the file, so this one gets no class metadata, debug info or
    /// HMR code. It is in the `.d.ts`.
    pub namespace: Option<std::string::String>,
    /// Declared directly in a `case` or `default` clause. ngtsc adds no
    /// statements there either.
    pub in_switch_case: bool,
}

impl DeclaredClass<'_, '_> {
    /// Whether ngtsc adds statements next to the class: class metadata, debug
    /// info, HMR code.
    pub fn takes_statements(&self) -> bool {
        self.namespace.is_none() && !self.in_switch_case
    }
}

/// Every class declaration of `program`, top-level and nested alike, in the
/// order ngtsc compiles them: source order, except that the classes declared
/// in a class's members come before it. Classes in a `declare` namespace or
/// module and `declare class`es are left out, as are class expressions:
/// TypeScript rejects decorators on those.
pub fn declared_classes<'p, 'a>(
    program: &'p oxc_ast::ast::Program<'a>,
) -> std::vec::Vec<DeclaredClass<'p, 'a>> {
    classes_and_type_keys(program).0
}

/// [`declared_classes`], and whether `program` may have a computed key of a type
/// (`type T = { [K]: string }`), which the same walk sees.
pub fn classes_and_type_keys<'p, 'a>(
    program: &'p oxc_ast::ast::Program<'a>,
) -> (std::vec::Vec<DeclaredClass<'p, 'a>>, bool) {
    use oxc_ast::ast::{
        Class, ClassElement, Declaration, ExportDefaultDeclarationKind, Statement,
        TSMethodSignature, TSPropertySignature,
    };
    use oxc_ast_visit::Visit;

    #[derive(Default)]
    struct Nested<'a> {
        classes: std::vec::Vec<(*const Class<'a>, Option<std::string::String>, bool)>,
        // The classes declared directly in a `namespace` body, with its
        // dotted name.
        namespace_members: rustc_hash::FxHashMap<*const Class<'a>, std::string::String>,
        // The names of the namespaces being walked, outermost first.
        namespaces: std::vec::Vec<&'a str>,
        // The classes declared directly in a `case` clause.
        switch_case_members: rustc_hash::FxHashSet<*const Class<'a>>,
        // Whether a member of a type or of a class has a computed key, or
        // there is something that isn't walked here.
        has_type_keys: bool,
    }
    impl<'a> Visit<'a> for Nested<'a> {
        fn visit_ts_property_signature(&mut self, member: &TSPropertySignature<'a>) {
            self.has_type_keys |= member.key.is_computed();
            oxc_ast_visit::walk::walk_ts_property_signature(self, member);
        }
        fn visit_ts_method_signature(&mut self, member: &TSMethodSignature<'a>) {
            self.has_type_keys |= member.key.is_computed();
            oxc_ast_visit::walk::walk_ts_method_signature(self, member);
        }
        fn visit_class_element(&mut self, member: &ClassElement<'a>) {
            self.has_type_keys |= member.computed();
            oxc_ast_visit::walk::walk_class_element(self, member);
        }
        fn visit_class(&mut self, class: &Class<'a>) {
            oxc_ast_visit::walk::walk_class(self, class);
            if class.is_declaration() && !class.declare {
                let namespace = self.namespace_members.remove(&std::ptr::from_ref(class));
                let in_switch_case = self.switch_case_members.remove(&std::ptr::from_ref(class));
                self.classes.push((class, namespace, in_switch_case));
            }
        }
        fn visit_switch_case(&mut self, case: &oxc_ast::ast::SwitchCase<'a>) {
            for stmt in &case.consequent {
                if let Statement::ClassDeclaration(class) = stmt {
                    self.switch_case_members.insert(std::ptr::from_ref(&**class));
                }
            }
            oxc_ast_visit::walk::walk_switch_case(self, case);
        }
        fn visit_ts_namespace_declaration(
            &mut self,
            namespace: &oxc_ast::ast::TSNamespaceDeclaration<'a>,
        ) {
            if namespace.declare {
                self.has_type_keys = true;
            } else {
                self.namespaces.push(namespace.id.name.as_str());
                oxc_ast_visit::walk::walk_ts_namespace_declaration(self, namespace);
                self.namespaces.pop();
            }
        }
        fn visit_ts_module_block(&mut self, block: &oxc_ast::ast::TSModuleBlock<'a>) {
            for stmt in &block.body {
                let class = match stmt {
                    Statement::ClassDeclaration(class) => class,
                    Statement::ExportDeclaration(export) => match &export.declaration {
                        Declaration::ClassDeclaration(class) => class,
                        _ => continue,
                    },
                    _ => continue,
                };
                self.namespace_members
                    .insert(std::ptr::from_ref(&**class), self.namespaces.join("."));
            }
            oxc_ast_visit::walk::walk_ts_module_block(self, block);
        }
        fn visit_ts_external_module_declaration(
            &mut self,
            _: &oxc_ast::ast::TSExternalModuleDeclaration<'a>,
        ) {
            self.has_type_keys = true;
        }
        fn visit_ts_global_declaration(&mut self, _: &oxc_ast::ast::TSGlobalDeclaration<'a>) {
            self.has_type_keys = true;
        }
    }

    let mut classes = std::vec::Vec::new();
    let mut has_type_keys = false;
    for stmt in &program.body {
        let class = match stmt {
            Statement::ClassDeclaration(class) => Some(class),
            Statement::ExportDefaultDeclaration(export) => match &export.declaration {
                ExportDefaultDeclarationKind::ClassDeclaration(class) => Some(class),
                _ => None,
            },
            Statement::ExportDeclaration(export) => match &export.declaration {
                Declaration::ClassDeclaration(class) => Some(class),
                _ => None,
            },
            _ => None,
        };
        let mut nested = Nested::default();
        match class {
            Some(class) => oxc_ast_visit::walk::walk_class(&mut nested, class),
            None => nested.visit_statement(stmt),
        }
        has_type_keys |= nested.has_type_keys;
        for (class, namespace, in_switch_case) in nested.classes {
            // SAFETY: the visitor saw `class` while walking `stmt`, which is
            // borrowed from `program` for `'p` and not mutated meanwhile.
            let class = unsafe { &*class };
            classes.push(DeclaredClass {
                class,
                top_level: stmt,
                nested: true,
                namespace,
                in_switch_case,
            });
        }
        if let Some(class) = class {
            classes.push(DeclaredClass {
                class,
                top_level: stmt,
                nested: false,
                namespace: None,
                in_switch_case: false,
            });
        }
    }
    (classes, has_type_keys)
}

#[cfg(test)]
mod tests {
    use super::{file_line_and_column, line_and_column};

    #[test]
    fn a_leading_bom_of_a_file_takes_no_column() {
        assert_eq!(file_line_and_column("\u{FEFF}ab", 4), (1, 2));
        assert_eq!(file_line_and_column("\u{FEFF}a\nb", 6), (2, 2));
        // Only one, and only at the start.
        assert_eq!(file_line_and_column("\u{FEFF}\u{FEFF}a", 6), (1, 2));
        assert_eq!(file_line_and_column("a\u{FEFF}b", 4), (1, 3));
        assert_eq!(file_line_and_column("ab", 1), (1, 2));
        // An offset in or right after the BOM, or past the end, does not panic.
        for offset in 0..=3 {
            assert_eq!(file_line_and_column("\u{FEFF}ab", offset), (1, 1), "{offset}");
        }
        assert_eq!(file_line_and_column("\u{FEFF}ab", 99), (1, 3));
        assert_eq!(file_line_and_column("\u{FEFF}", 1), (1, 1));
        assert_eq!(file_line_and_column("", 0), (1, 1));
        // A CR right before the offset still counts as part of a CRLF.
        assert_eq!(file_line_and_column("\u{FEFF}a\r\nb", 5), line_and_column("a\r\nb", 2));
    }

    #[test]
    fn line_and_column_still_counts_a_bom() {
        assert_eq!(line_and_column("\u{FEFF}ab", 4), (1, 3));
    }
}
